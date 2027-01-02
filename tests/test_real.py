"""Speech integration tests using a single tinyasr ASR model and its VAD."""

import asyncio
import os
import sys
import wave
from collections.abc import AsyncIterator
from pathlib import Path

import pytest

import aioasr as asr
from aioasr import _engine, bench

FIXTURES = Path(__file__).parent / "fixtures"
WAV = FIXTURES / "speech.wav"


def read_pcm() -> bytes:
    with wave.open(str(WAV), "rb") as wav:
        return wav.readframes(wav.getnframes())


def test_real_file_pcm_resampling_and_concurrency(model: asr.ModelFiles, tmp_path: Path) -> None:
    pcm = read_pcm()
    stereo = tmp_path / "stereo.wav"
    with wave.open(str(stereo), "wb") as wav:
        wav.setparams((2, 2, 32_000, 0, "NONE", ""))
        wav.writeframes(b"".join(pcm[i : i + 2] * 4 for i in range(0, len(pcm), 2)))

    async def scenario() -> None:
        async with asr.open(model, language="en", workers=2, max_pending=2) as speech:
            assert speech.languages == ("en", "es", "it", "pt")
            assert speech.chunk_ms > 0
            wav_result, pcm_result, stereo_result = await asyncio.gather(
                speech.recognize(WAV),
                speech.recognize(asr.PCM(pcm, format=asr.PCMFormat(16_000))),
                speech.recognize(stereo),
            )
            assert "quiet library opens early" in wav_result.text.lower()
            assert "before the rain began" in wav_result.text.lower()
            assert wav_result == pcm_result
            assert stereo_result.text == wav_result.text
            assert wav_result.language == "en"
            assert wav_result.duration == pytest.approx(5.3)
            assert [word.start for word in wav_result.words] == sorted(
                word.start for word in wav_result.words
            )
            assert wav_result.to_srt()
            assert wav_result.to_vtt().startswith("WEBVTT\n")
            async with speech.segments(WAV) as parts:
                assert (await anext(parts)).words
            with pytest.raises(asr.AudioError):
                await speech.text(asr.PCM(b"x", format=asr.PCMFormat(16_000)))
            with pytest.raises(asr.AudioError):
                await speech.text(tmp_path / "missing.wav")
            with pytest.raises(asr.LanguageError):
                await speech.text(WAV, language="xx")
            with pytest.raises(asr.LanguageError, match="only en, es, it, pt"):
                await speech.text(WAV, language="ar")
            assert (await speech.recognize(WAV, language="en-US")).language == "en"
            assert await speech.text(WAV) == wav_result.text
        with pytest.raises(asr.ClosedError):
            await speech.text(WAV)

    asyncio.run(asyncio.wait_for(scenario(), 30))


def test_compressed_files(model: asr.ModelFiles, tmp_path: Path) -> None:
    """Opus in both of its modes, MP3 and AAC, each in the container it is usually in."""

    async def scenario() -> None:
        async with asr.open(model, language="en") as speech:
            for name in ("speech.ogg", "speech.webm", "speech.mp3", "speech.m4a"):
                talk = await speech.recognize(FIXTURES / name)
                assert "quiet library" in talk.text.lower(), name
                assert "before the rain began" in talk.text.lower(), name
                assert talk.duration == pytest.approx(5.3, abs=0.05), name

            cut = tmp_path / "voice"  # Without an ending, and only the first part
            cut.write_bytes((FIXTURES / "speech.ogg").read_bytes()[:9000])
            assert "quiet library" in (await speech.text(cut)).lower()
            cut.write_bytes(b"this is not music")
            with pytest.raises(asr.AudioError, match="cannot read this kind of file"):
                await speech.text(cut)

    asyncio.run(asyncio.wait_for(scenario(), 60))


def test_real_live_iteration_manual_flush_and_cancellation(model: asr.ModelFiles) -> None:
    pcm = read_pcm()
    layout = asr.PCMFormat(16_000)

    async def chunks() -> AsyncIterator[bytes]:
        for offset in range(0, len(pcm), 3200):
            yield pcm[offset : offset + 3200]

    async def scenario() -> None:
        async with asr.open(model, language="en", max_pending=1) as speech:
            events = [event async for event in speech.stream(chunks(), format=layout)]
            assert any(isinstance(event, asr.Partial) and event.text for event in events)
            final = " ".join(event.text for event in events if isinstance(event, asr.Final))
            assert "quiet library" in final.lower()

            async with speech.session(format=layout) as session:
                manual = []
                for offset in range(0, len(pcm), 6400):
                    manual.extend(await session.send(pcm[offset : offset + 6400]))
                manual.extend(await session.finish())
                assert "quiet library" in " ".join(
                    event.text.lower() for event in manual if isinstance(event, asr.Final)
                )
                assert await session.finish() == ()
                with pytest.raises(asr.SessionClosedError):
                    await session.send(b"")

            started = asyncio.Event()

            async def blocked() -> AsyncIterator[bytes]:
                started.set()
                await asyncio.Future[None]()
                yield b""

            async def consume() -> None:
                async with speech.stream(blocked(), format=layout) as stream:
                    await anext(stream)

            task = asyncio.create_task(consume())
            await started.wait()
            task.cancel()
            with pytest.raises(asyncio.CancelledError):
                await task
            assert "quiet library" in (await speech.text(WAV)).lower()

    asyncio.run(asyncio.wait_for(scenario(), 30))


def test_real_concurrent_sessions_and_files(model: asr.ModelFiles) -> None:
    pcm = read_pcm()
    layout = asr.PCMFormat(16_000)

    async def listen(speech: asr.Recognizer) -> str:
        text = []
        async with speech.session(format=layout) as session:
            for offset in range(0, len(pcm), 3200):
                text.extend(await session.send(pcm[offset : offset + 3200]))
            text.extend(await session.finish())
        return " ".join(event.text for event in text if isinstance(event, asr.Final))

    async def scenario() -> None:
        async with asr.open(model, language="en", workers=2) as speech:
            assert 1 <= speech.threads <= 4
            alone = await speech.text(WAV)
            *files, first, second, third = await asyncio.gather(
                *(speech.text(WAV) for _ in range(8)), *(listen(speech) for _ in range(3))
            )
            assert set(files) == {alone}
            for text in (first, second, third):
                assert "quiet library" in text.lower()

    asyncio.run(asyncio.wait_for(scenario(), 120))


def test_real_close_with_work_in_flight(model: asr.ModelFiles) -> None:
    async def scenario() -> None:
        async with asr.open(model, language="en") as speech:
            tasks = [asyncio.create_task(speech.text(WAV)) for _ in range(20)]
            await asyncio.sleep(0.05)
        results = await asyncio.gather(*tasks, return_exceptions=True)
        assert all(isinstance(result, (str, asr.ClosedError)) for result in results)
        assert any(isinstance(result, asr.ClosedError) for result in results)

    asyncio.run(asyncio.wait_for(scenario(), 30))


def test_real_open_without_a_block(model: asr.ModelFiles) -> None:
    pcm = read_pcm()
    layout = asr.PCMFormat(16_000)
    speech = asr.open(model, language="en")  # No event loop runs yet
    with pytest.raises(asr.ASRError, match="not loaded"):
        _ = speech.languages

    async def first_use() -> list[str]:
        return await asyncio.gather(*(speech.text(WAV) for _ in range(4)))

    async def live() -> str:
        session = speech.session(format=layout)
        events = [*await session.send(pcm), *await session.finish()]
        with pytest.raises(asr.SessionClosedError):
            await session.send(pcm)
        assert await session.finish() == ()

        stopped = await speech.session(format=layout)
        assert stopped.language == "en"
        task = asyncio.create_task(stopped.send(pcm))
        await asyncio.sleep(0.01)
        await stopped.aclose()
        with pytest.raises(asr.ASRError):
            await task
        return " ".join(event.text for event in events if isinstance(event, asr.Final))

    # Each run has its own event loop, and the model stays loaded.
    texts = asyncio.run(asyncio.wait_for(first_use(), 30))
    engine = speech._engine
    assert len(set(texts)) == 1 and "quiet library" in texts[0].lower()
    assert "quiet library" in asyncio.run(asyncio.wait_for(live(), 30)).lower()
    assert speech._engine is engine

    async def close() -> None:
        assert await speech is speech
        await speech.aclose()
        await speech.aclose()
        with pytest.raises(asr.ClosedError):
            await speech.text(WAV)

    asyncio.run(asyncio.wait_for(close(), 30))


def test_real_cancel_and_close_while_loading(model: asr.ModelFiles) -> None:
    async def scenario() -> None:
        speech = asr.open(model, language="en")
        one, other = (asyncio.create_task(speech.text(WAV)) for _ in range(2))
        await asyncio.sleep(0.01)
        one.cancel()
        assert "quiet library" in (await other).lower()  # Still gets its model
        assert one.cancelled()
        await speech.aclose()

        speech = asr.open(model, language="en")
        task = asyncio.create_task(speech.text(WAV))
        await asyncio.sleep(0.01)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert speech._engine is None and speech._loading is None
        assert "quiet library" in (await speech.text(WAV)).lower()  # Loads again
        await speech.aclose()

        speech = asr.open(model, language="en")
        task = asyncio.create_task(speech.text(WAV))
        await asyncio.sleep(0.01)
        await speech.aclose()
        with pytest.raises(asr.ClosedError):
            await task
        assert speech._engine is None

        missing = asr.open(asr.ModelFiles("missing.tzf", model.vad), language="en")
        for _ in range(2):  # The second call tries again
            with pytest.raises(asr.ModelError):
                await missing.text(WAV)

    asyncio.run(asyncio.wait_for(scenario(), 60))


@pytest.mark.skipif(sys.platform != "linux", reason="reads /proc")
def test_real_memory_returns_after_close(model: asr.ModelFiles) -> None:
    def resident() -> float:
        pages = int(Path("/proc/self/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE") / 1e6

    async def cycle() -> None:
        async with asr.open(model, language="en", workers=4, threads=1) as speech:
            await asyncio.gather(*(speech.text(WAV) for _ in range(4)))

    async def scenario() -> None:
        for _ in range(3):
            await cycle()
        before = resident()
        for _ in range(10):
            await cycle()
        # One loaded model is about 50 MB, so a single one left behind fails.
        assert resident() - before < 30

    asyncio.run(asyncio.wait_for(scenario(), 120))


def test_real_benchmark_report(model: asr.ModelFiles) -> None:
    report = asyncio.run(asyncio.wait_for(bench.run(WAV, model, "en", runs=1, workers=2), 300))
    assert report.one_thread > 0 and report.parallel > 0
    assert report.audio >= 60
    assert report.first_text is not None
    assert report.memory_mb is None or report.memory_mb > 30
    assert "real time" in report.markdown()


def test_only_a_language_follows_the_list(
    model: asr.ModelFiles, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    async def bundle(*_: object) -> asr.ModelFiles:
        return model

    looked: list[tuple[Path, str]] = []
    monkeypatch.setattr(asr.ModelCache, "_bundle", bundle)
    monkeypatch.setattr(_engine, "_update", lambda *args: looked.append(args))
    cache = asr.ModelCache(tmp_path)

    async def scenario() -> None:
        async with asr.open("en-es-it-pt", language="en", cache=cache):
            pass
        async with asr.open(language="en", cache=cache, download=False):
            pass
        async with asr.open(model, language="en", cache=cache):
            pass
        assert not looked
        async with asr.open(language="English", cache=cache):
            pass
        assert looked == [(tmp_path, "en")]

    asyncio.run(scenario())


@pytest.mark.skipif(
    os.environ.get("AIOASR_TEST_DOWNLOAD") != "1", reason="requires the catalog cache"
)
def test_real_catalog_shortcut(model: asr.ModelFiles) -> None:
    async def scenario() -> None:
        text = await asr.text(WAV, language="en", download=False)
        assert "quiet library" in text.lower()

    asyncio.run(asyncio.wait_for(scenario(), 30))

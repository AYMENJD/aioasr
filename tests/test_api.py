from __future__ import annotations

import asyncio
import gzip
import hashlib
import io
import os
import random
import shutil
from pathlib import Path
from threading import get_ident
from typing import TYPE_CHECKING, get_type_hints
from urllib.error import URLError

import pytest

import aioasr as asr
from aioasr import _models

if TYPE_CHECKING:
    from collections.abc import Callable
    from threading import Event
    from urllib.request import Request


def test_timed_tokens_and_subtitles() -> None:
    text = asr.Result(
        "ja",
        3.0,
        (asr.Segment((asr.Word("雨", 0.0, 0.4), asr.Word("です。", 0.4, 2.5, join=True))),),
    )
    assert text.text == "雨です。"
    assert text.words[-1].end == 2.5
    assert text.to_srt() == "1\n00:00:00,000 --> 00:00:02,500\n雨です。\n"
    assert text.to_vtt() == "WEBVTT\n\n00:00:00.000 --> 00:00:02.500\n雨です。\n"
    assert asr.Result(None, 0.0, ()).to_vtt() == "WEBVTT\n\n"


def _result(text: str, *, join: bool = False) -> asr.Result:
    tokens = list(text) if join else text.split()
    words = tuple(asr.Word(t, i * 0.4, i * 0.4 + 0.3, join and i > 0) for i, t in enumerate(tokens))
    return asr.Result("en", len(words) * 0.4, (asr.Segment(words),))


def test_long_speech_becomes_readable_subtitles() -> None:
    said = (
        "Under certain conditions, you may hear the roar of the water rushing from the rock at a "
        "distance of half a mile, or even more. Or you may not hear it until within a few rods."
    )
    cues = [cue.split("\n") for cue in _result(said).to_srt().split("\n\n")]
    lines = [line for cue in cues for line in cue[2:] if line]
    assert " ".join(lines) == said
    assert all(len(line) <= 42 for line in lines)
    assert all(len([line for line in cue[2:] if line]) <= 2 for cue in cues)
    # A new sentence starts a new cue
    assert any(cue[2].startswith("Or you") for cue in cues)


def test_subtitles_without_spaces() -> None:
    said = "昨日は雨でしたが、今日はとても良い天気です。明日も晴れるといいですね。" * 3
    cues = [cue.split("\n")[2:] for cue in _result(said, join=True).to_srt(width=16).split("\n\n")]
    lines = [line for cue in cues for line in cue if line]
    assert "".join(lines) == said
    assert all(len(line) <= 16 for line in lines)
    assert not any(line[0] in "、。" for line in lines)


def test_subtitle_limits() -> None:
    with pytest.raises(ValueError, match="positive"):
        _result("Hello.").to_srt(width=0)
    word = "a" * 60
    assert word in _result(f"{word} end").to_vtt()


def test_invalid_options() -> None:
    with pytest.raises(ValueError, match="sample_rate"):
        asr.PCMFormat(0)
    with pytest.raises(ValueError, match="choose either"):
        asr.DecodeOptions(hotwords=("word",), context_sources=(("word", 1.0),))
    with pytest.raises(ValueError, match="beam"):
        asr.LiveOptions(beam=0)


def test_invalid_limits() -> None:
    files = asr.ModelFiles("missing.tzf", "missing.onnx")
    for limits in ({"workers": 0}, {"threads": 0}, {"threads": 1.5}, {"max_pending": 5000}):
        with pytest.raises(ValueError, match=next(iter(limits))):
            asr.open(files, **limits)


def test_engine_reports_its_kernels() -> None:
    assert asr.KERNELS in {
        *("ssse3", "avx", "avx2", "avx-vnni", "avx512-vnni"),
        *("neon", "neon-dotprod", "neon-i8mm", "portable"),
    }


def test_public_annotations_resolve_at_runtime() -> None:
    assert get_type_hints(asr.open)["model"] == asr.ModelFiles | str | None
    assert get_type_hints(asr.Recognizer.recognize)["return"] is asr.Result
    assert get_type_hints(asr.ModelFiles)["asr"] == asr.PathInput


def test_catalog_selection_and_offline_error(tmp_path: Path) -> None:
    async def scenario() -> None:
        cache = asr.ModelCache(tmp_path / "models")
        bundle = next(model for model in cache.list() if model.id == "en-es-it-pt")
        assert "pt" in bundle.languages
        with pytest.raises(asr.ModelNotCachedError):
            await asr.open(language="pt", cache=cache, download=False)
        with pytest.raises(asr.LanguageError):
            asr.open(language="no-such-language")
        assert not cache.root.exists()

    asyncio.run(asyncio.wait_for(scenario(), 15))


@pytest.mark.parametrize(
    ("given", "code"),
    [
        ("en", "en"),
        (" EN ", "en"),
        ("English", "en"),
        ("en-US", "en"),
        ("pt_br", "pt"),
        ("es-419", "es"),
        ("nb-NO", "no-Bokmål"),
        ("no-bokmål", "no-Bokmål"),
        ("iw", "he"),
        ("zh-TW", "zh-Hant"),
        ("zh-hans-cn", "zh-Hans"),
        ("sr-Latn-RS", "sr-Latn"),
        ("sr-Cyrl", "sr"),
        ("Farsi", "fa"),
    ],
)
def test_language_is_understood(given: str, code: str) -> None:
    assert _models._language(given) == code
    assert code in _models._model_for(given).languages


def test_language_errors_help() -> None:
    assert set(asr.LANGUAGES) == set(_models._candidates())
    assert list(asr.LANGUAGES.values()) == sorted(asr.LANGUAGES.values())
    for given, hint in (
        ("englsh", "unknown language 'englsh', did you mean 'en' (English)?"),
        ("jp", "unknown language 'jp', did you mean 'ja' (Japanese)?"),
        ("xx", "unknown language 'xx', see aioasr.LANGUAGES"),
    ):
        with pytest.raises(asr.LanguageError) as caught:
            asr.open(language=given)
        assert str(caught.value) == hint
    with pytest.raises(asr.LanguageError, match=r"does not know Arabic \(ar\), only fr, de"):
        asr.open("fr-de", language="ar")
    # A model without the written form still knows the language
    assert _models._language("nb", ("nl", "no")) == "no"


def test_concurrent_cache_population(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, caplog: pytest.LogCaptureFixture
) -> None:
    caplog.set_level("INFO", logger="aioasr")
    compressed = gzip.compress(b"test weights")
    asset: _models._Asset = {
        "path": "model.tzf.gz",
        "sha256": hashlib.sha256(compressed).hexdigest(),
        "bytes": len(compressed),
    }
    downloaded: list[Path] = []

    def fetch(
        info: _models._Asset, output: Path, stop: Event, report: Callable[[int], None]
    ) -> None:
        assert info == asset
        assert not stop.is_set()
        downloaded.append(output)
        output.write_bytes(compressed)

    monkeypatch.setitem(_models._ASSETS, "test-model", asset)
    monkeypatch.setattr(_models, "_fetch", fetch)

    async def scenario() -> None:
        cache = asr.ModelCache(tmp_path / "models")
        one, two = await asyncio.gather(
            cache._asset("test-model", True), cache._asset("test-model", True)
        )
        assert one == two
        assert one.read_bytes() == b"test weights"
        assert await cache._asset("test-model", False) == one

        # A copy has another time, which is fine as long as its content is right
        shutil.copytree(tmp_path / "models", tmp_path / "copy", copy_function=shutil.copyfile)
        copy = asr.ModelCache(tmp_path / "copy")
        moved = await copy._asset("test-model", False)
        assert moved.read_bytes() == b"test weights"
        moved.write_bytes(b"other weight")
        os.utime(moved, (1, 1))  # The clock of Windows may not have moved since the check
        with pytest.raises(asr.ModelNotCachedError):
            await copy._asset("test-model", False)

        one.write_bytes(b"damaged")
        with pytest.raises(asr.ModelNotCachedError):
            await cache._asset("test-model", False)
        assert len(downloaded) == 1
        assert [(record.levelname, record.getMessage()) for record in caplog.records] == [
            (
                "WARNING",
                f"Downloading test-model (0.0 MB) to {tmp_path / 'models'}, only this once",
            ),
            ("WARNING", "Downloaded test-model in 0.0 s"),
        ]

    asyncio.run(asyncio.wait_for(scenario(), 15))


class _Server:
    """Stands in for `urlopen`. An answer is how many bytes arrive before it breaks."""

    def __init__(self, content: bytes, answers: list[int | Exception], ranges: bool = True) -> None:
        self.content, self.answers, self.ranges = content, answers, ranges
        self.starts: list[int] = []

    def __call__(self, request: Request, **_: object) -> _Server:
        start = int((request.get_header("Range") or "bytes=0-")[6:-1])
        self.starts.append(start)
        answer = self.answers.pop(0)
        if isinstance(answer, Exception):
            raise answer
        self.status = 206 if start and self.ranges else 200
        self.body = io.BytesIO(self.content[start if self.ranges else 0 :][:answer])
        return self

    def __enter__(self) -> _Server:
        return self

    def __exit__(self, *_: object) -> None:
        pass

    def geturl(self) -> str:
        return "https://example.invalid/model"

    def read(self, size: int) -> bytes:
        return self.body.read(size)


@pytest.fixture
def weights(monkeypatch: pytest.MonkeyPatch) -> tuple[bytes, bytes]:
    plain = random.Random(7).randbytes(400_000)
    packed = gzip.compress(plain)
    asset: _models._Asset = {
        "path": "test-model.tzf.gz",
        "sha256": hashlib.sha256(packed).hexdigest(),
        "bytes": len(packed),
    }
    monkeypatch.setitem(_models._ASSETS, "test-model", asset)
    monkeypatch.setattr(_models, "_PAUSE", 0.0)
    return plain, packed


def test_download_survives_a_bad_connection(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, weights: tuple[bytes, bytes]
) -> None:
    plain, packed = weights
    server = _Server(packed, [100_000, URLError("reset"), 150_000, 10**9])
    monkeypatch.setattr("urllib.request.urlopen", server)
    seen: list[tuple[str, int, int]] = []

    async def scenario() -> None:
        thread = get_ident()

        def progress(model: str, done: int, total: int) -> None:
            assert get_ident() == thread
            seen.append((model, done, total))

        cache = asr.ModelCache(tmp_path, on_progress=progress)
        path = await cache._asset("test-model", True)
        assert path.read_bytes() == plain
        assert seen[-1] == ("test-model", len(packed), len(packed))
        assert not list(tmp_path.rglob("*.part"))

    asyncio.run(asyncio.wait_for(scenario(), 15))
    assert server.starts == [0, 100_000, 100_000, 250_000]
    assert [done for _, done, _ in seen] == sorted({done for _, done, _ in seen})


@pytest.mark.parametrize("ranges", [True, False])
@pytest.mark.parametrize("damaged", [True, False])
def test_download_continues_in_the_next_run(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    caplog: pytest.LogCaptureFixture,
    weights: tuple[bytes, bytes],
    ranges: bool,
    damaged: bool,
) -> None:
    caplog.set_level("WARNING", logger="aioasr")
    plain, packed = weights
    cache = asr.ModelCache(tmp_path)
    offline = [URLError("no network")] * (_models._RETRIES + 1)
    monkeypatch.setattr("urllib.request.urlopen", _Server(packed, [300_000, *offline]))
    with pytest.raises(asr.ModelError, match=r"stopped at 0\.3 of 0\.4 MB.*no network"):
        asyncio.run(cache._asset("test-model", True))
    (part,) = tmp_path.rglob("*.part")
    assert part.read_bytes() == packed[:300_000]
    if damaged:
        part.write_bytes(b"x" * 300_000)

    # Without any answer it gives up at once
    down = _Server(packed, [URLError("no network")])
    monkeypatch.setattr("urllib.request.urlopen", down)
    with pytest.raises(asr.ModelError, match="no network"):
        asyncio.run(cache._asset("test-model", True))

    server = _Server(packed, [10**9, 10**9], ranges)
    monkeypatch.setattr("urllib.request.urlopen", server)
    path = asyncio.run(cache._asset("test-model", True))
    assert path.read_bytes() == plain
    assert server.starts == ([300_000, 0] if damaged else [300_000])
    started, finished = (record.getMessage() for record in caplog.records[-2:])
    assert started.endswith("continuing at 0.3 MB")
    assert finished.startswith("Downloaded test-model in ")


def test_load_error_returns_through_async_bridge(tmp_path: Path) -> None:
    model = asr.ModelFiles(tmp_path / "missing.tzf", tmp_path / "vad.onnx")
    with pytest.raises(asr.ModelError, match=r"missing\.tzf"):
        asyncio.run(asyncio.wait_for(asr.open(model).text("any.wav"), 15))

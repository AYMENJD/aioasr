from __future__ import annotations

import asyncio
import gzip
import hashlib
import inspect
import os
import shutil
from pathlib import Path
from typing import TYPE_CHECKING, get_type_hints

import pytest

import aioasr as asr
from aioasr import _models

if TYPE_CHECKING:
    from threading import Event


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
            asyncio.run(asr.Recognizer.load(files, **limits))


def test_engine_reports_its_kernels() -> None:
    assert asr.KERNELS in {
        *("ssse3", "avx", "avx2", "avx-vnni", "avx512-vnni"),
        *("neon", "neon-dotprod", "neon-i8mm", "portable"),
    }


def test_public_annotations_resolve_at_runtime() -> None:
    assert get_type_hints(inspect.unwrap(asr.open))["model"] == asr.ModelFiles | str | None
    assert get_type_hints(asr.Recognizer.recognize)["return"] is asr.Result
    assert get_type_hints(asr.ModelFiles)["asr"] == asr.PathInput


def test_catalog_selection_and_offline_error(tmp_path: Path) -> None:
    async def scenario() -> None:
        cache = asr.ModelCache(tmp_path / "models")
        bundle = next(model for model in cache.list() if model.id == "en-es-it-pt")
        assert "pt" in bundle.languages
        with pytest.raises(asr.ModelNotCachedError):
            await asr.Recognizer.load(language="pt", cache=cache, download=False)
        with pytest.raises(asr.LanguageError):
            await asr.Recognizer.load(language="no-such-language", cache=cache, download=False)
        assert not cache.root.exists()

    asyncio.run(asyncio.wait_for(scenario(), 15))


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

    def fetch(info: _models._Asset, output: Path, stop: Event) -> None:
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
        assert [record.getMessage() for record in caplog.records] == [
            f"Downloading test-model (0.0 MB) to {tmp_path / 'models'}"
        ]

    asyncio.run(asyncio.wait_for(scenario(), 15))


def test_load_error_returns_through_async_bridge(tmp_path: Path) -> None:
    model = asr.ModelFiles(tmp_path / "missing.tzf", tmp_path / "vad.onnx")
    with pytest.raises(asr.ModelError, match=r"missing\.tzf"):
        asyncio.run(asyncio.wait_for(asr.Recognizer.load(model), 15))

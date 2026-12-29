"""The command line. Recognition itself is replaced, except in the last test."""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import wave
from collections.abc import Callable
from pathlib import Path

import pytest

import aioasr as asr
from aioasr import __main__ as cli

SPEECH = Path(__file__).parent / "fixtures" / "speech.wav"
Run = Callable[..., tuple[int, str, str]]


@pytest.fixture
def run(monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]) -> Run:
    async def recognize(path: Path, **_: object) -> asr.Result:
        try:
            with wave.open(str(path)) as sound:
                seconds = sound.getnframes() / sound.getframerate()
        except wave.Error:
            raise asr.AudioError(f"{path}: aioasr cannot read this kind of file") from None
        words = (asr.Word("مرحبا", 0.5, 1.0), asr.Word("there.", 1.0, 1.5))
        return asr.Result("en", seconds, (asr.Segment(words),))

    monkeypatch.setattr(asr, "recognize", recognize)

    def call(*args: object) -> tuple[int, str, str]:
        try:
            code = cli.main([str(arg) for arg in args])
        except SystemExit as stop:
            code = int(stop.code or 0)
        return code, *capsys.readouterr()

    return call


def silence(path: Path) -> Path:
    with wave.open(str(path), "wb") as sound:
        sound.setparams((1, 2, 16_000, 0, "NONE", ""))
        sound.writeframes(bytes(64_000))
    return path


def test_text_and_formats(run: Run, tmp_path: Path) -> None:
    talk = silence(tmp_path / "talk.wav")
    assert run(talk) == (0, "مرحبا there.\n", "")
    assert run(talk, "-f", "vtt")[1].startswith("WEBVTT\n")
    data = json.loads(run(talk, "-f", "json")[1])
    assert (data["text"], data["duration"]) == ("مرحبا there.", 2.0)
    assert data["segments"][0]["words"][1] == {
        "text": "there.",
        "start": 1.0,
        "end": 1.5,
        "join": False,
    }

    # The ending of the output picks the format
    code, out, err = run(talk, "-o", tmp_path / "new" / "talk.srt")
    assert (code, out) == (0, "") and "talk.srt" in err
    assert (tmp_path / "new" / "talk.srt").read_text(encoding="utf-8").startswith("1\n00:00:00,500")


def test_several_files(run: Run, tmp_path: Path) -> None:
    one, two = silence(tmp_path / "one.wav"), silence(tmp_path / "two.wav")
    missing = tmp_path / "missing.wav"
    code, out, err = run(one, missing, two)
    assert code == 1
    assert out == f"{one}: مرحبا there.\n{two}: مرحبا there.\n"
    assert f"{missing}: " in err

    texts = tmp_path / "texts"
    assert run(one, two, "-o", texts, "-f", "srt")[0] == 0
    assert sorted(path.name for path in texts.iterdir()) == ["one.srt", "two.srt"]


def test_no_recording_is_overwritten(run: Run, tmp_path: Path) -> None:
    talk = silence(tmp_path / "talk.wav")
    before = talk.read_bytes()
    assert run(talk, "-o", talk)[0] == 2
    assert run(talk, talk, "-o", tmp_path)[0] == 2  # Both would become talk.txt
    assert run(talk, SPEECH, "-o", talk)[0] == 2
    assert run(talk, SPEECH, "-f", "srt")[0] == 2
    assert talk.read_bytes() == before


def test_rare_formats_need_ffmpeg(
    run: Run, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    broken = tmp_path / "broken.mp3"
    broken.write_bytes(b"this is not music")
    if ffmpeg := shutil.which("ffmpeg"):
        song = tmp_path / "talk.flac"
        subprocess.run([ffmpeg, "-v", "error", "-i", SPEECH, song], check=True)
        assert run(song)[:2] == (0, "مرحبا there.\n")
        code, _, err = run(broken)
        assert code == 1 and "ffmpeg cannot read it" in err
    monkeypatch.setattr(shutil, "which", lambda _: None)
    code, _, err = run(broken)
    assert code == 1 and "ffmpeg is not installed" in err and err.count("broken.mp3") == 1


def test_models_and_mistakes(run: Run, tmp_path: Path) -> None:
    code, out, _ = run("models", "--cache", tmp_path)
    assert code == 0 and "en-es-it-pt" in out and str(tmp_path) in out
    code, _, err = run(SPEECH, "-l", "xx")
    assert code == 1 and "aioasr languages" in err
    code, _, err = run(SPEECH, "-l", "en", "--offline", "--cache", tmp_path)
    assert code == 1 and "aioasr download" in err
    assert run("download")[0] == 2
    assert run()[1].startswith("usage: aioasr")
    assert run(SPEECH, "-l", "en", "--workers", "0")[0] == 2

    code, out, _ = run("languages")
    assert code == 0
    assert "\nen   English\n" in out
    assert "\nzh   Chinese (zh-Hans, zh-Hant)\n" in out


def test_download_status(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    status = cli._Status()
    status.progress("en-es-it-pt", 1, 4)
    assert capsys.readouterr().err == ""  # Not a terminal, so no line that changes

    monkeypatch.setattr(sys.stderr, "isatty", lambda: True)
    status.progress("en", 1, 4_000_000)
    status.progress("en", 2, 4_000_000)
    status.progress("en", 2_000_000, 4_000_000)
    status.say("Connection lost")
    line = len("en 50% of 4.0 MB")
    expected = "\ren 0% of 4.0 MB\ren 50% of 4.0 MB\r" + " " * line + "\rConnection lost\n"
    assert capsys.readouterr().err == expected


def test_real_speech(
    model: asr.ModelFiles, run: Run, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    async def files(*_: object) -> asr.ModelFiles:
        return model

    monkeypatch.setattr(asr.ModelCache, "_bundle", files)
    code, out, _ = run(SPEECH, SPEECH, "-l", "en", "-w", 2, "--hotword", "library")
    assert code == 0 and out.lower().count("quiet library opens early") == 2

"""Typed, asynchronous, on-device speech recognition for Python."""

from __future__ import annotations

import asyncio

from . import _native
from ._catalog import LID, VAD
from ._engine import Recognizer, Session, Stream, _call, _detect, _load_id, _path, _view
from ._errors import (
    ASRError,
    AudioError,
    ClosedError,
    LanguageDetectionError,
    LanguageError,
    ModelError,
    ModelNotCachedError,
    SessionClosedError,
)
from ._languages import LANGUAGES
from ._models import ModelCache, ModelFiles, ModelInfo
from ._types import (
    PCM,
    AudioSource,
    DecodeOptions,
    Encoding,
    Event,
    Final,
    LanguageGuess,
    LiveOptions,
    Partial,
    PathInput,
    PCMBytes,
    PCMFormat,
    Replace,
    Result,
    Segment,
    TurnScore,
    Word,
)

__all__ = [
    "ENGINE_VERSION",
    "KERNELS",
    "LANGUAGES",
    "PCM",
    "ASRError",
    "AudioError",
    "AudioSource",
    "ClosedError",
    "DecodeOptions",
    "Encoding",
    "Event",
    "Final",
    "LanguageDetectionError",
    "LanguageError",
    "LanguageGuess",
    "LiveOptions",
    "ModelCache",
    "ModelError",
    "ModelFiles",
    "ModelInfo",
    "ModelNotCachedError",
    "PCMBytes",
    "PCMFormat",
    "Partial",
    "PathInput",
    "Recognizer",
    "Replace",
    "Result",
    "Segment",
    "Session",
    "SessionClosedError",
    "Stream",
    "TurnScore",
    "Word",
    "open",
    "recognize",
    "text",
]

ENGINE_VERSION = _native.ENGINE_VERSION
"""Version of the tinyasr engine inside this package."""

KERNELS = _native.KERNELS
"""The code the engine picked for this processor, such as `avx2` or `neon-dotprod`."""


def open(
    model: ModelFiles | str | None = None,
    *,
    language: str | None = None,
    download: bool = True,
    cache: ModelCache | None = None,
    lid: PathInput | None = None,
    workers: int = 1,
    threads: int | None = None,
    max_pending: int = 16,
) -> Recognizer:
    """Keep a model for many recordings. It is loaded once.

    `async with` loads it now and closes it at the end of the block. `await` loads it now and
    leaves closing to you, with `Recognizer.aclose`. Without either, it loads on first use.

    Args:
        model: ID of a model, or `ModelFiles`. Without it, `language` picks the model, and newer
            models are used when they come out.
        language: Language of the recordings: a code such as `en` or `pt-BR`, or a name such as
            `English`. Each call can override it. It is needed here, unless you name a model.
        download: Allow downloads. With `False` no network is used, and a missing model raises
            `ModelNotCachedError`.
        cache: Where models are kept.
        lid: Path of the language identification model, for `Recognizer.detect_language`.
        workers: Recordings or live sessions that are decoded at the same time, up to 64.
        threads: Threads that speed up each of them. The default uses up to 4 of the
            available cores, shared between the workers.
        max_pending: Pieces of audio that may wait for a worker, over all calls.
    """
    return Recognizer(model, language, download, cache, lid, workers, threads, max_pending)


async def recognize(
    source: AudioSource,
    *,
    language: str | None = None,
    download: bool = True,
    cache: ModelCache | None = None,
    options: DecodeOptions | None = None,
) -> Result:
    """Recognize one recording, with the time of every word.

    The model is loaded for this call and closed after it, which costs time and memory on
    every call. In a bot, a server or a loop, use `open` once and call it on the recognizer.

    Args:
        source: Path of an audio or video file, or `PCM` in memory.
        language: Language of the recording, such as `ar` or `en`. Without it the
            language is detected first.
        download: Allow downloads. With `False` a missing model raises an error.
        cache: Where models are kept.
        options: How text is chosen.

    Raises:
        LanguageDetectionError: There is speech, but the language is not clear.
        ModelNotCachedError: The model is missing and downloads are turned off.
        AudioError: The recording cannot be read.
    """
    cache = cache or ModelCache()
    if language is None:
        lid = await cache._asset(LID, download)
        vad = await cache._asset(VAD, download)
        identifier = await _load_id(lid, vad)
        listed = await asyncio.to_thread(cache._listed)
        guess = await _detect(identifier, source, listed.bases)
        if guess is None:
            if isinstance(source, PCM):
                with _view(source.data, source.format) as view:
                    duration = len(view) / source.format.frame_bytes / source.format.sample_rate
            else:
                path = _path(source)
                assert path is not None
                duration = await _call(_native.duration(path))
            return Result(None, duration, ())
        if guess.score < 0.5:
            raise LanguageDetectionError(
                f"language detection confidence was low ({guess.language}, {guess.score:.2f}); "
                "pass language= explicitly"
            )
        language = guess.language
    async with open(language=language, cache=cache, download=download) as engine:
        return await engine.recognize(source, options=options)


async def text(
    source: AudioSource,
    *,
    language: str | None = None,
    download: bool = True,
    cache: ModelCache | None = None,
    options: DecodeOptions | None = None,
) -> str:
    """Recognize one recording and return only its text. It takes what `recognize` takes.

    The model is loaded for this call and closed after it, which costs time and memory on
    every call. In a bot, a server or a loop, use `open` once and call it on the recognizer.

    Args:
        source: Path of an audio or video file, or `PCM` in memory.
        language: Language of the recording. Without it the language is detected first.
        download: Allow downloads. With `False` a missing model raises an error.
        cache: Where models are kept.
        options: How text is chosen.
    """
    return (
        await recognize(
            source,
            language=language,
            download=download,
            cache=cache,
            options=options,
        )
    ).text

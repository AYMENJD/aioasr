"""Async recognition, file iteration, and live decoder lifetime."""

from __future__ import annotations

import asyncio
import tempfile
from collections.abc import AsyncGenerator, AsyncIterable
from contextlib import asynccontextmanager
from dataclasses import dataclass
from pathlib import Path
from types import TracebackType
from typing import TYPE_CHECKING, Generic, TypeVar

from . import _native
from ._errors import (
    ASRError,
    AudioError,
    ClosedError,
    LanguageError,
    ModelError,
    SessionClosedError,
)
from ._models import ModelCache, ModelFiles, _local_files, _model_for
from ._types import (
    PCM,
    AudioSource,
    DecodeOptions,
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

if TYPE_CHECKING:
    from collections.abc import Awaitable, Iterator

    from ._native import RawEvent, RawWord, Reply

T = TypeVar("T")
_DEFAULT_FORMAT = PCMFormat(16_000)
_DEFAULT_OPTIONS = DecodeOptions()
_DEFAULT_LIVE = LiveOptions()


def _message(exc: RuntimeError) -> ASRError:
    kind, _, message = str(exc).partition(":")
    errors = {
        "audio": AudioError,
        "model": ModelError,
        "language": LanguageError,
        "closed": ClosedError,
    }
    return errors.get(kind, ASRError)(message or str(exc))


async def _call(awaitable: Awaitable[T]) -> T:
    try:
        return await awaitable
    except RuntimeError as error:
        raise _message(error) from error


async def _cleanup(awaitable: Awaitable[None]) -> None:
    task = asyncio.ensure_future(awaitable)
    try:
        await asyncio.shield(task)
    except asyncio.CancelledError:
        await task
        raise


def _view(data: PCMBytes, layout: PCMFormat) -> memoryview:
    try:
        view = memoryview(data).cast("B")
    except (TypeError, ValueError) as err:
        raise AudioError("PCM data must expose a contiguous buffer") from err
    if len(view) % layout.frame_bytes:
        raise AudioError("PCM data ends with an incomplete frame")
    return view


def _blocks(data: PCMBytes, layout: PCMFormat, seconds: float) -> Iterator[bytes]:
    with _view(data, layout) as view:
        size = int(layout.sample_rate * seconds) * layout.frame_bytes
        for i in range(0, len(view), size):
            yield bytes(view[i : i + size])


def _path(source: AudioSource) -> Path | None:
    return None if isinstance(source, PCM) else Path(source).expanduser()


def _words(words: list[RawWord]) -> tuple[Word, ...]:
    return tuple(Word(*word) for word in words)


def _events(raw: list[RawEvent], options: LiveOptions) -> tuple[Event, ...]:
    result: list[Event] = []
    for tag, before, after, at, score in raw:
        if tag == 0:
            result.append(Partial(_words(before), _words(after)))
        elif tag == 1:
            result.append(Final(_words(before)))
        elif tag == 2:
            result.append(Replace(_words(before)))
        elif options.turn_scores:
            result.append(TurnScore(at, score))
    return tuple(result)


@dataclass(slots=True)
class _Progress:
    language: str | None = None
    duration: float = 0.0

    def update(self, reply: Reply) -> None:
        self.language, self.duration = reply[:2]


class Stream(Generic[T]):
    """Results that arrive one by one in an `async for` loop.

    Use it as `async with` if you may leave the loop early, so the decoder is
    released at once.
    """

    def __init__(self, iterator: AsyncGenerator[T, None]) -> None:
        self._iterator = iterator

    def __aiter__(self) -> Stream[T]:
        return self

    async def __anext__(self) -> T:
        return await anext(self._iterator)

    async def __aenter__(self) -> Stream[T]:
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        await self.aclose()

    async def aclose(self) -> None:
        """Stop reading and release the decoder."""
        await self._iterator.aclose()


class Session:
    """A live recording that you feed yourself. `Recognizer.session` opens it."""

    def __init__(
        self, job: _native.Job, language: str, layout: PCMFormat, options: LiveOptions
    ) -> None:
        self._job = job
        self.language = language
        self.format = layout
        self._options = options
        self._closed = False
        self._finished = False
        self._lock = asyncio.Lock()

    async def send(self, data: PCMBytes) -> tuple[Event, ...]:
        """Send the next samples and return what changed in the text.

        A cancelled call closes the session, because it is not known how much was heard.

        Args:
            data: Whole frames in the format of the session, of any length.
        """
        async with self._lock:
            if self._closed or self._finished:
                raise SessionClosedError("live session finished or closed")
            events: list[Event] = []
            try:
                for block in _blocks(data, self.format, 0.25):
                    reply = await _call(self._job.push(block))
                    events.extend(_events(reply[4], self._options))
            except (asyncio.CancelledError, ClosedError):
                self._closed = True
                self._job.abort()
                raise
            return tuple(events)

    async def finish(self) -> tuple[Event, ...]:
        """Say that no more audio comes, and return the last text."""
        async with self._lock:
            if self._closed:
                raise SessionClosedError("live session closed")
            if self._finished:
                return ()
            try:
                reply = await _call(self._job.finish())
            except (asyncio.CancelledError, ClosedError):
                self._closed = True
                self._job.abort()
                raise
            self._finished = True
            return _events(reply[4], self._options)

    async def aclose(self) -> None:
        """Stop without waiting for the last text."""
        self._closed = True
        await _cleanup(self._job.close())


class Recognizer:
    """A loaded model. Get one from `open`, or from `Recognizer.load` to close it yourself.

    Many tasks can use it at the same time, on the event loop that opened it. `languages`
    has the codes it knows and `threads` the number of threads per worker.
    """

    def __init__(
        self,
        engine: _native.Engine,
        language: str | None,
        identifier: _native.Identifier | None,
    ) -> None:
        self._engine = engine
        self._language = language
        self._identifier = identifier
        self._loop = asyncio.get_running_loop()
        self._closed = False
        self._close_task: asyncio.Future[None] | None = None
        self._slots = asyncio.Semaphore(128)
        self.languages = tuple(engine.languages)
        self.chunk_ms = engine.chunk_ms
        self.threads = engine.threads

    @classmethod
    async def load(
        cls,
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
        """Load a model without a block, for programs with a start and a stop function.

        It takes what `open` takes. Call `Recognizer.aclose` when you are done.

        Args:
            model: ID of a catalog model, or `ModelFiles`.
            language: Language of the recordings.
            download: Allow downloads.
            cache: Where models are kept.
            lid: Path of the language identification model.
            workers: Recordings decoded at the same time.
            threads: Threads that speed up each of them.
            max_pending: Pieces of audio that may wait for a worker.
        """
        for key, value, maximum in (
            ("workers", workers, 64),
            ("threads", threads, 128),
            ("max_pending", max_pending, 4096),
        ):
            if key == "threads" and value is None:
                continue
            if not isinstance(value, int) or not 1 <= value <= maximum:
                raise ValueError(f"{key} must be an integer from 1 to {maximum}")
        if model is None:
            if language is None:
                raise LanguageError("pass language= or specify a model")
            model = _model_for(language).id
        if isinstance(model, str):
            model = await (cache or ModelCache())._bundle(model, download)
        with tempfile.TemporaryDirectory(prefix="aioasr-") as directory:
            asr, vad, paragraphs = await _local_files(model, Path(directory))
            identifier = await _load_id(Path(lid), vad) if lid is not None else None
            task = asyncio.ensure_future(
                _call(_native.load(asr, vad, paragraphs, workers, threads, max_pending))
            )
            try:
                engine = await asyncio.shield(task)
            except asyncio.CancelledError:
                result = await asyncio.gather(task, return_exceptions=True)
                if isinstance(result[0], _native.Engine):
                    await _cleanup(result[0].close())
                raise
        return cls(engine, language, identifier)

    def _check(self) -> None:
        if self._closed:
            raise ClosedError("recognizer closed")
        if self._loop is not asyncio.get_running_loop():
            raise RuntimeError("use the recognizer on the event loop that opened it")

    @asynccontextmanager
    async def _job(
        self,
        *,
        language: str | None,
        wav: Path | None,
        layout: PCMFormat,
        options: DecodeOptions,
        live: bool = False,
    ) -> AsyncGenerator[tuple[_native.Job, Reply], None]:
        self._check()
        async with self._slots:
            self._check()
            try:
                job = self._engine.job()
            except RuntimeError as error:
                raise _message(error) from error
            low_cpu = isinstance(options, LiveOptions) and options.low_cpu
            try:
                reply = await _call(
                    job.start(
                        live,
                        wav,
                        layout.sample_rate,
                        layout.channels,
                        layout.encoding,
                        (language or self._language or ""),
                        options.beam,
                        low_cpu,
                        options.hotwords,
                        options.context_sources,
                        options.context_score or 0.0,
                    )
                )
                yield job, reply
            finally:
                job.abort()
                await _cleanup(job.close())

    async def _parts(
        self,
        source: AudioSource,
        language: str | None,
        options: DecodeOptions,
        progress: _Progress,
    ) -> AsyncGenerator[Segment, None]:
        layout = source.format if isinstance(source, PCM) else _DEFAULT_FORMAT
        async with self._job(
            language=language, wav=_path(source), layout=layout, options=options
        ) as (job, start):
            progress.update(start)
            if isinstance(source, PCM):
                for block in _blocks(source.data, source.format, 2.0):
                    reply = await _call(job.push(block))
                    progress.update(reply)
                    for words in reply[3]:
                        if words:
                            yield Segment(_words(words))
                reply = await _call(job.finish())
                progress.update(reply)
                for words in reply[3]:
                    if words:
                        yield Segment(_words(words))
            else:
                done = False
                while not done:
                    reply = await _call(job.step())
                    progress.update(reply)
                    done = reply[2]
                    for words in reply[3]:
                        if words:
                            yield Segment(_words(words))

    def segments(
        self,
        source: AudioSource,
        *,
        language: str | None = None,
        options: DecodeOptions | None = None,
    ) -> Stream[Segment]:
        """Recognize a recording and give each piece of speech as soon as it is ready.

        Args:
            source: Path of a WAV file, or `PCM` in memory.
            language: Language of this recording.
            options: How text is chosen.
        """
        return Stream(self._parts(source, language, options or _DEFAULT_OPTIONS, _Progress()))

    async def recognize(
        self,
        source: AudioSource,
        *,
        language: str | None = None,
        options: DecodeOptions | None = None,
    ) -> Result:
        """Recognize a recording, with the time of every word.

        Args:
            source: Path of a WAV file, or `PCM` in memory.
            language: Language of this recording.
            options: How text is chosen.
        """
        progress = _Progress()
        async with Stream(
            self._parts(source, language, options or _DEFAULT_OPTIONS, progress)
        ) as parts:
            collected = tuple([part async for part in parts])
        return Result(progress.language, progress.duration, collected)

    async def text(
        self,
        source: AudioSource,
        *,
        language: str | None = None,
        options: DecodeOptions | None = None,
    ) -> str:
        """Recognize a recording and return only its text.

        Args:
            source: Path of a WAV file, or `PCM` in memory.
            language: Language of this recording.
            options: How text is chosen.
        """
        return (await self.recognize(source, language=language, options=options)).text

    @asynccontextmanager
    async def session(
        self, *, format: PCMFormat, language: str | None = None, options: LiveOptions | None = None
    ) -> AsyncGenerator[Session, None]:
        """Recognize live audio that you send yourself, for example from a WebSocket.

        Call `Session.finish` before the block ends to get the last words.

        Args:
            format: Layout of the samples.
            language: Language of the speaker.
            options: How text is chosen, and which events are sent.
        """
        settings = options or _DEFAULT_LIVE
        async with self._job(
            language=language, wav=None, layout=format, options=settings, live=True
        ) as (job, start):
            stream = Session(job, start[0], format, settings)
            try:
                yield stream
            finally:
                stream._closed = True

    def stream(
        self,
        chunks: AsyncIterable[PCMBytes],
        *,
        format: PCMFormat,
        language: str | None = None,
        options: LiveOptions | None = None,
    ) -> Stream[Event]:
        """Recognize live audio from an async iterator, for example a microphone.

        Args:
            chunks: Whole frames of samples, in order and of any length.
            format: Layout of the samples.
            language: Language of the speaker.
            options: How text is chosen, and which events are sent.
        """

        async def events() -> AsyncGenerator[Event, None]:
            async with self.session(format=format, language=language, options=options) as session:
                async for chunk in chunks:
                    for event in await session.send(chunk):
                        yield event
                for event in await session.finish():
                    yield event

        return Stream(events())

    async def detect_language(
        self, source: AudioSource, *, candidates: tuple[str, ...] | None = None
    ) -> LanguageGuess | None:
        """Tell which language a recording is in, or `None` if nobody speaks.

        Open the recognizer with `lid=` for this, see `ModelCache.download_lid`.

        Args:
            source: Path of a WAV file, or `PCM` in memory.
            candidates: Languages to choose from. The default is the languages of the model.
        """
        self._check()
        if self._identifier is None:
            raise ModelError("language identification requires lid= when opening the recognizer")
        return await _detect(self._identifier, source, candidates or self.languages)

    async def aclose(self) -> None:
        """Release the model. Calls that still run end with `ClosedError`."""
        if self._close_task is None:
            self._check()
            self._closed = True
            self._close_task = asyncio.ensure_future(_call(self._engine.close()))
        await _cleanup(self._close_task)


async def _load_id(path: Path, vad: Path) -> _native.Identifier:
    return await _call(_native.load_identifier(path.expanduser(), vad))


async def _detect(
    identifier: _native.Identifier, source: AudioSource, candidates: tuple[str, ...]
) -> LanguageGuess | None:
    if isinstance(source, PCM):
        fmt = source.format
        with _view(source.data, fmt) as view:
            stride = fmt.sample_rate * 30 * fmt.frame_bytes
            for i in range(0, len(view), stride):
                guess = await _call(
                    identifier.detect(
                        None,
                        bytes(view[i : i + stride]),
                        fmt.sample_rate,
                        fmt.channels,
                        fmt.encoding,
                        candidates,
                    )
                )
                if guess is not None:
                    return LanguageGuess(*guess)
        return None
    result = await _call(identifier.detect(_path(source), None, 16_000, 1, "s16le", candidates))
    return LanguageGuess(*result) if result is not None else None

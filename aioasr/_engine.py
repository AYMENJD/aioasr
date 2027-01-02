"""Async recognition, file iteration, and live decoder lifetime."""

from __future__ import annotations

import asyncio
import tempfile
import threading
from collections.abc import AsyncGenerator, AsyncIterable, Generator
from contextlib import AbstractAsyncContextManager, asynccontextmanager
from dataclasses import dataclass
from pathlib import Path
from types import TracebackType
from typing import TYPE_CHECKING, Any, Generic, TypeVar

from . import _catalog, _native
from ._errors import (
    ASRError,
    AudioError,
    ClosedError,
    LanguageError,
    ModelError,
    SessionClosedError,
)
from ._models import ModelCache, ModelFiles, _language, _local_files, _update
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
    """A live recording that you feed yourself. `Recognizer.session` makes it.

    Use it with `async with`, or keep it and call `finish` or `aclose` at the end.
    `format` is the layout of the samples.
    """

    def __init__(
        self,
        context: AbstractAsyncContextManager[tuple[_native.Job, Reply]],
        layout: PCMFormat,
        options: LiveOptions,
    ) -> None:
        self.format = layout
        self._context = context
        self._options = options
        self._job: _native.Job | None = None
        self._language: str | None = None
        self._closed = False
        self._finished = False
        self._lock = asyncio.Lock()

    def __await__(self) -> Generator[Any, None, Session]:
        return self.__aenter__().__await__()

    async def __aenter__(self) -> Session:
        async with self._lock:
            await self._start()
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        await self.aclose()

    @property
    def language(self) -> str | None:
        """Language of the speaker, or `None` before the session has started."""
        return self._language

    async def _start(self) -> _native.Job:
        if self._closed or self._finished:
            raise SessionClosedError("live session finished or closed")
        if self._job is None:
            try:
                self._job, reply = await self._context.__aenter__()
            except BaseException:
                self._closed = True
                raise
            self._language = reply[0]
            if self._closed:  # By another task, while this one was starting
                raise SessionClosedError("live session closed")
        return self._job

    async def _release(self) -> None:
        if self._job is not None:
            self._job = None
            await self._context.__aexit__(None, None, None)

    async def send(self, data: PCMBytes) -> tuple[Event, ...]:
        """Send the next samples and return what changed in the text.

        A cancelled call closes the session, because it is not known how much was heard.

        Args:
            data: Whole frames in the format of the session, of any length.
        """
        async with self._lock:
            job = await self._start()
            events: list[Event] = []
            try:
                for block in _blocks(data, self.format, 0.25):
                    reply = await _call(job.push(block))
                    events.extend(_events(reply[4], self._options))
            except (asyncio.CancelledError, ClosedError):
                self._closed = True
                await self._release()
                raise
            return tuple(events)

    async def finish(self) -> tuple[Event, ...]:
        """Say that no more audio comes, and return the last text. This ends the session."""
        async with self._lock:
            if self._finished:
                return ()
            job = await self._start()
            try:
                reply = await _call(job.finish())
                self._finished = True
            except BaseException:
                self._closed = True
                raise
            finally:
                await self._release()
            return _events(reply[4], self._options)

    async def aclose(self) -> None:
        """Stop without waiting for the last text."""
        self._closed = True
        if self._job is not None:
            self._job.abort()  # Ends a call that still runs, which holds the lock
        async with self._lock:
            await self._release()


class Recognizer:
    """A model that is loaded once and used for many recordings. `open` makes it.

    It loads on first use. `await` it to load it earlier, or use `async with` to load it now
    and close it at the end of the block. Many tasks can use it at the same time.
    """

    def __init__(
        self,
        model: ModelFiles | str | None,
        language: str | None,
        download: bool,
        cache: ModelCache | None,
        lid: PathInput | None,
        workers: int,
        threads: int | None,
        max_pending: int,
    ) -> None:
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
            language = (cache or ModelCache())._language(language)
        elif language is not None and isinstance(model, str):
            info = _catalog.BUILTIN.find(model)
            if info is not None:  # Another one is only known once it is loaded
                language = _language(language, info.knows)
        self._model = model
        self._language = language
        self._download = download
        self._cache = cache
        self._lid = lid
        self._limits = (workers, threads, max_pending)
        self._engine: _native.Engine | None = None
        self._identifier: _native.Identifier | None = None
        self._loop: asyncio.AbstractEventLoop | None = None
        self._loading: asyncio.Task[None] | None = None
        self._waiting = 0
        self._closed = False
        self._update: threading.Event | None = None
        self._close_task: asyncio.Future[None] | None = None
        self._slots = asyncio.Semaphore(128)

    def __await__(self) -> Generator[Any, None, Recognizer]:
        return self._opened().__await__()

    async def _opened(self) -> Recognizer:
        await self._ready()
        return self

    async def __aenter__(self) -> Recognizer:
        try:
            await self._ready()
        except BaseException:
            await self.aclose()
            raise
        return self

    async def __aexit__(
        self,
        exc_type: type[BaseException] | None,
        exc: BaseException | None,
        traceback: TracebackType | None,
    ) -> None:
        await self.aclose()

    @property
    def languages(self) -> tuple[str, ...]:
        """Codes of the languages that the loaded model knows."""
        return tuple(self._loaded().languages)

    @property
    def chunk_ms(self) -> int:
        """Length of the pieces in which the loaded model hears live audio."""
        return self._loaded().chunk_ms

    @property
    def threads(self) -> int:
        """Threads for each worker."""
        return self._loaded().threads

    def _loaded(self) -> _native.Engine:
        if self._engine is None:
            raise ASRError("the model is not loaded yet, await the recognizer first")
        return self._engine

    def _check(self) -> None:
        if self._closed:
            raise ClosedError("recognizer closed")
        self._bind()

    def _bind(self) -> None:
        loop = asyncio.get_running_loop()
        if self._loop is loop:
            return
        if self._loop is not None and not self._loop.is_closed():
            raise RuntimeError("use the recognizer on the event loop that opened it")
        self._loop = loop
        # These may belong to the old loop
        self._loading = None
        self._slots = asyncio.Semaphore(128)

    async def _ready(self) -> _native.Engine:
        """Load the model, once for all tasks that ask for it at the same time."""
        self._check()
        if self._engine is not None:
            return self._engine
        if self._loading is None or self._loading.done():
            self._loading = asyncio.create_task(self._load())
            self._waiting = 0
        task = self._loading
        self._waiting += 1
        try:
            await asyncio.shield(task)
        except asyncio.CancelledError:
            if task.cancelled():
                raise ClosedError("recognizer closed") from None
            if task is self._loading:
                self._waiting -= 1
                if not self._waiting:  # Nobody else needs the model
                    self._loading = None
                    task.cancel()
                    await asyncio.gather(task, return_exceptions=True)
            raise
        self._check()
        return self._loaded()

    async def _load(self) -> None:
        model = self._model
        cache = self._cache or ModelCache()
        follow = model is None and self._download  # Whoever names a model wants that one
        if model is None or isinstance(model, str):
            model = await cache._bundle(model, self._language, self._download)
        with tempfile.TemporaryDirectory(prefix="aioasr-") as directory:
            asr, vad, paragraphs = await _local_files(model, Path(directory))
            identifier = await _load_id(Path(self._lid), vad) if self._lid is not None else None
            task = asyncio.ensure_future(_call(_native.load(asr, vad, paragraphs, *self._limits)))
            try:
                engine = await asyncio.shield(task)
            except asyncio.CancelledError:
                result = await asyncio.gather(task, return_exceptions=True)
                if isinstance(result[0], _native.Engine):
                    await _cleanup(result[0].close())
                raise
        self._engine, self._identifier = engine, identifier
        if follow and self._language is not None:
            self._update = _update(cache.root, self._language)

    @asynccontextmanager
    async def _job(
        self,
        *,
        language: str | None,
        path: Path | None,
        layout: PCMFormat,
        options: DecodeOptions,
        live: bool = False,
    ) -> AsyncGenerator[tuple[_native.Job, Reply], None]:
        engine = await self._ready()
        async with self._slots:
            self._check()
            language = language or self._language
            if language is not None:
                language = _language(language, engine.languages)
            try:
                job = engine.job()
            except RuntimeError as error:
                raise _message(error) from error
            low_cpu = isinstance(options, LiveOptions) and options.low_cpu
            try:
                reply = await _call(
                    job.start(
                        live,
                        path,
                        layout.sample_rate,
                        layout.channels,
                        layout.encoding,
                        language or "",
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
            language=language, path=_path(source), layout=layout, options=options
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
            source: Path of an audio or video file, or `PCM` in memory.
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
            source: Path of an audio or video file, or `PCM` in memory.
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
            source: Path of an audio or video file, or `PCM` in memory.
            language: Language of this recording.
            options: How text is chosen.
        """
        return (await self.recognize(source, language=language, options=options)).text

    def session(
        self, *, format: PCMFormat, language: str | None = None, options: LiveOptions | None = None
    ) -> Session:
        """Recognize live audio that you send yourself, for example from a WebSocket.

        Call `Session.finish` at the end to get the last words.

        Args:
            format: Layout of the samples.
            language: Language of the speaker.
            options: How text is chosen, and which events are sent.
        """
        settings = options or _DEFAULT_LIVE
        job = self._job(language=language, path=None, layout=format, options=settings, live=True)
        return Session(job, format, settings)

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
            source: Path of an audio or video file, or `PCM` in memory.
            candidates: Languages to choose from. The default is the languages of the model.
        """
        if self._lid is None:
            raise ModelError("language identification requires lid= when opening the recognizer")
        await self._ready()
        assert self._identifier is not None
        codes = tuple(_language(code) for code in candidates) if candidates else self.languages
        return await _detect(self._identifier, source, codes)

    async def aclose(self) -> None:
        """Release the model. Calls that still run end with `ClosedError`."""
        if self._close_task is None:
            self._bind()
            self._closed = True
            self._close_task = asyncio.ensure_future(self._close())
        await _cleanup(self._close_task)

    async def _close(self) -> None:
        if self._update is not None:
            self._update.set()
        if self._loading is not None:
            self._loading.cancel()
            await asyncio.gather(self._loading, return_exceptions=True)
        if self._engine is not None:
            await _call(self._engine.close())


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

"""Pinned model catalog and on-disk asset management."""

from __future__ import annotations

import asyncio
import errno
import gzip
import hashlib
import json
import logging
import os
import re
import sys
import tempfile
import time
from contextlib import closing, contextmanager, suppress
from dataclasses import dataclass
from difflib import get_close_matches
from importlib.resources import files
from pathlib import Path
from threading import Event
from typing import TYPE_CHECKING, TypedDict

from ._errors import LanguageError, ModelError, ModelNotCachedError
from ._languages import ALIASES, COUNTRIES, LANGUAGES
from ._types import PathInput

if TYPE_CHECKING:
    import ssl
    from collections.abc import Callable, Generator, Iterable
    from typing import TypeVar

    T = TypeVar("T")
    _Report = Callable[[str, int, int], None]

_log = logging.getLogger("aioasr")
_BLOCK = 256 * 1024
_CHUNK = 64 * 1024  # Small, to show progress on a slow connection
_RETRIES = 5
_PAUSE = 1.0
_LOCAL_LIMIT = 256 * 1024 * 1024


class _Broken(Exception):
    """The connection failed, and it is worth another try."""


@dataclass(frozen=True, slots=True)
class ModelFiles:
    """A model as files on your disk. Files that end in `.gz` are unpacked while loading.

    Args:
        asr: The speech model, a `.tzf` file.
        vad: The model that finds speech, `silero_vad.onnx`.
        paragraphs: The model that divides the text into paragraphs.
    """

    asr: PathInput
    vad: PathInput
    paragraphs: PathInput | None = None


@dataclass(frozen=True, slots=True)
class ModelInfo:
    """A model of the catalog.

    Args:
        id: Name to open or download it with.
        languages: Codes of the languages it knows.
        download_bytes: Size of its download.
    """

    id: str
    languages: tuple[str, ...]
    download_bytes: int


class _Asset(TypedDict, total=False):
    path: str
    bytes: int
    sha256: str
    languages: list[str]


_catalog = json.loads(files("aioasr").joinpath("_catalog.json").read_text(encoding="utf-8"))
_REV: str = _catalog["revision"]
_ASSETS: dict[str, _Asset] = _catalog["assets"]
_BASE = f"https://huggingface.co/TelegramMessenger/TinyASR/resolve/{_REV}"
_MODELS = tuple(
    ModelInfo(name, tuple(item["languages"]), item["bytes"])
    for name, item in _ASSETS.items()
    if "languages" in item
)


_CODES = tuple(dict.fromkeys(code for info in _MODELS for code in info.languages))
_BY_NAME = {name.lower(): code for code, name in LANGUAGES.items()}


def _find(language: str, codes: Iterable[str]) -> str | None:
    """The one of `codes` that a code, a name or a code with a region stands for."""
    known = {code.lower(): code for code in codes}
    wanted = language.strip().replace("_", "-").lower()
    # `pt-BR` is `pt`, but `no-such-language` is not `no`
    region = re.fullmatch(r"([a-z]{2,3}(?:-[a-z]{4})?)-(?:[a-z]{2}|[0-9]{3})", wanted)
    for form in (wanted, region[1]) if region else (wanted,):
        same = ALIASES.get(form) or _BY_NAME.get(form) or form
        for code in (form, same.lower(), same.partition("-")[0] if same != form else form):
            if code in known:
                return known[code]
    return None


def _language(language: str, codes: Iterable[str] = _CODES) -> str:
    """Like `_find`, with an error that helps."""
    codes = tuple(codes)
    if code := _find(language, codes):
        return code
    if code := _find(language, _CODES):
        name = LANGUAGES[code.partition("-")[0]]
        raise LanguageError(f"this model does not know {name} ({code}), only {', '.join(codes)}")
    wanted = language.strip().lower()
    close = get_close_matches(wanted, (*LANGUAGES, *_BY_NAME), n=1)
    code = COUNTRIES.get(wanted) or (_BY_NAME.get(close[0], close[0]) if close else None)
    hint = f"did you mean {code!r} ({LANGUAGES[code]})?" if code else "see aioasr.LANGUAGES"
    raise LanguageError(f"unknown language {language!r}, {hint}")


def _model_for(language: str) -> ModelInfo:
    code = _language(language)
    return next(info for info in _MODELS if code in info.languages)


def _candidates() -> tuple[str, ...]:
    return tuple(
        dict.fromkeys(code for info in _MODELS for code in info.languages if "-" not in code)
    )


def _default_root() -> Path:
    if os.name == "nt":
        return Path(os.environ.get("LOCALAPPDATA", str(Path.home()))) / "aioasr" / "Cache"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Caches" / "aioasr"
    return Path(os.environ.get("XDG_CACHE_HOME", str(Path.home() / ".cache"))) / "aioasr"


async def _background(work: Callable[[Event], T]) -> T:
    """Give blocking I/O a cooperative stop flag and wait for its cleanup."""
    stop = Event()
    task = asyncio.create_task(asyncio.to_thread(work, stop))
    try:
        return await asyncio.shield(task)
    except asyncio.CancelledError:
        stop.set()
        await asyncio.gather(task, return_exceptions=True)
        raise


def _check(stop: Event) -> None:
    if stop.is_set():
        raise ModelError("asset preparation cancelled")


@contextmanager
def _lock(path: Path, stop: Event) -> Generator[None, None, None]:
    with path.open("a+b") as handle:
        if os.name == "nt":
            import msvcrt

            if handle.tell() == 0:
                handle.write(b"\0")
                handle.flush()
            while True:
                _check(stop)
                handle.seek(0)
                try:
                    msvcrt.locking(handle.fileno(), msvcrt.LK_NBLCK, 1)
                except OSError as error:
                    if error.errno not in (errno.EACCES, errno.EAGAIN, errno.EDEADLK):
                        raise
                    stop.wait(0.05)
                else:
                    break
        else:
            import fcntl

            while True:
                _check(stop)
                try:
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    stop.wait(0.05)
                else:
                    break
        yield


def _mark(path: Path, digest: str, marker: Path) -> None:
    """Note what a checked file looks like, so the next start does not have to read it."""
    stat = path.stat()
    with tempfile.TemporaryDirectory(dir=marker.parent, prefix=".mark-") as work:
        stage = Path(work) / marker.name
        stage.write_text(json.dumps([stat.st_size, stat.st_mtime_ns, digest]), encoding="utf-8")
        stage.replace(marker)


def _cached(path: Path, marker: Path) -> bool:
    try:
        stat = path.stat()
        size, changed, digest = json.loads(marker.read_text(encoding="utf-8"))
        if stat.st_size != size:
            return False
        if stat.st_mtime_ns == changed:
            return True
        # Copies, archives and container images change the time, so look at the content
        sha = hashlib.sha256()
        with path.open("rb") as file:
            while block := file.read(_BLOCK):
                sha.update(block)
        if sha.hexdigest() != digest:
            return False
        with suppress(OSError):  # The folder may be read-only
            _mark(path, digest, marker)
        return True
    except (OSError, ValueError, TypeError):
        return False


def _unpack(source: Path, dest: Path, stop: Event, limit: int) -> str:
    """Unpack a gzip file and return the SHA-256 of its content."""
    total = 0
    digest = hashlib.sha256()
    try:
        with gzip.open(source, "rb") as compressed, dest.open("wb") as output:
            while block := compressed.read(_BLOCK):
                _check(stop)
                total += len(block)
                if total > limit:
                    raise ModelError(f"{source.name}: decompressed data exceeds expected limit")
                digest.update(block)
                output.write(block)
    except (OSError, EOFError) as err:
        raise ModelError(f"cannot unpack {source.name}: {err}") from err
    return digest.hexdigest()


def _blocks(url: str, start: int, context: ssl.SSLContext) -> Generator[bytes, None, None]:
    """Read a file from the network, from a byte on. It ends early if the connection breaks."""
    from http.client import HTTPException
    from urllib.error import HTTPError
    from urllib.request import Request, urlopen

    request = Request(url, headers={"Range": f"bytes={start}-"} if start else {})
    try:
        with urlopen(request, timeout=20, context=context) as response:
            if not response.geturl().lower().startswith("https://"):
                raise ModelError("model download redirected to a non-HTTPS URL")
            skip = 0 if response.status == 206 else start  # The server sent it from the beginning
            while block := response.read(_CHUNK):
                if skip < len(block):
                    yield block[skip:]
                skip = max(0, skip - len(block))
    except HTTPError as error:
        if error.code < 500 and error.code not in (408, 429):
            raise ModelError(f"the server answered {error.code} {error.reason}") from error
        raise _Broken(str(error)) from error
    except (OSError, HTTPException) as error:
        raise _Broken(str(error) or type(error).__name__) from error


def _fetch(asset: _Asset, part: Path, stop: Event, report: Callable[[int], None]) -> None:
    """Download into `part`, after what an earlier try left there."""
    # Import on download only. Local inference is usable on Python builds without ssl.
    import ssl

    context = ssl.create_default_context()
    total = asset["bytes"]
    digest = hashlib.sha256()
    done = 0
    if part.exists():
        with part.open("rb") as file:
            while block := file.read(_BLOCK):
                digest.update(block)
                done += len(block)
    kept = done
    arrived = False
    failures = 0
    with part.open("ab") as file:
        report(done)
        while done < total:
            reason = "the connection was closed"
            try:
                with closing(_blocks(f"{_BASE}/{asset['path']}", done, context)) as blocks:
                    for block in blocks:
                        _check(stop)
                        file.write(block)
                        digest.update(block)
                        done += len(block)
                        arrived, failures = True, 0
                        if done > total:
                            break
                        report(done)
            except _Broken as error:
                reason = str(error)
            if done < total:
                failures += 1
                if not arrived or failures > _RETRIES:
                    raise ModelError(
                        f"cannot download {Path(asset['path']).name}, "
                        f"stopped at {done / 1e6:.1f} of {total / 1e6:.1f} MB: {reason}"
                    )
                _log.info("Connection lost, trying again: %s", reason)
                stop.wait(_PAUSE * 2 ** (failures - 1))
                _check(stop)
    if done == total and digest.hexdigest() == asset["sha256"]:
        return
    part.unlink()
    if kept:  # The old part may be the damaged one
        return _fetch(asset, part, stop, report)
    raise ModelError(f"downloaded file failed verification: {asset['path']}")


def _prepare(root: Path, key: str, download: bool, stop: Event, report: _Report) -> Path:
    asset = _ASSETS[key]
    folder = root / asset["sha256"][:24]
    name = Path(asset["path"]).name.removesuffix(".gz")
    target = folder / name
    marker = folder / "verified.json"
    if _cached(target, marker):
        return target
    if not download:
        raise ModelNotCachedError(
            f"{name} is missing from {root}; allow downloads or use ModelFiles"
        )
    try:
        folder.mkdir(parents=True, exist_ok=True)
        with _lock(folder / ".lock", stop):
            if _cached(target, marker):
                return target
            model, total = key.partition(".")[0], asset["bytes"]
            part = folder / "download.part"
            if part.exists() and part.stat().st_size > total:
                part.unlink()
            kept = part.stat().st_size if part.exists() else 0
            # Warnings, because Python shows nothing below that unless a program asks for it,
            # and a first run that waits in silence looks broken
            _log.warning(
                "Downloading %s (%.1f MB) to %s, %s",
                model,
                total / 1e6,
                root,
                f"continuing at {kept / 1e6:.1f} MB" if kept else "only this once",
            )
            began = time.monotonic()
            _fetch(asset, part, stop, lambda done: report(model, done, total))
            with tempfile.TemporaryDirectory(dir=folder, prefix=".unpack-") as work:
                stage = Path(work) / name
                digest = _unpack(part, stage, stop, _LOCAL_LIMIT)
                _check(stop)
                stage.replace(target)
                _mark(target, digest, marker)
            part.unlink()
            _log.warning("Downloaded %s in %.1f s", model, time.monotonic() - began)
        return target
    except (OSError, ImportError, ValueError) as err:
        raise ModelError(f"cannot prepare {name}: {err}") from err


class ModelCache:
    """The folder that downloaded models are kept in.

    Every download is checked against a known SHA-256 before it is used, and processes
    that need the same model wait for one download. A download that breaks off continues
    where it stopped, also in the next run.

    Args:
        root: Folder for the models. The default is the cache folder of the user.
        on_progress: Called in your event loop while a model is downloaded, with its name,
            the bytes that are there and the bytes in total.
    """

    def __init__(
        self,
        root: PathInput | None = None,
        *,
        on_progress: Callable[[str, int, int], None] | None = None,
    ) -> None:
        self.root = Path(root).expanduser() if root is not None else _default_root()
        self._on_progress = on_progress

    def _reporter(self) -> _Report:
        call = self._on_progress
        if call is None:
            return lambda model, done, total: None
        loop = asyncio.get_running_loop()

        def report(model: str, done: int, total: int) -> None:
            loop.call_soon_threadsafe(call, model, done, total)

        return report

    def list(self) -> tuple[ModelInfo, ...]:
        """List all models that can be downloaded. This does not use the network."""
        return _MODELS

    async def download(self, model_id: str, *, paragraphs: bool = False) -> ModelFiles:
        """Download a model, if it is not there yet, and return its files.

        Args:
            model_id: Name of the model, from `ModelCache.list`.
            paragraphs: Also download the model that divides text into paragraphs.
        """
        return await self._bundle(model_id, True, paragraphs)

    async def download_lid(self) -> Path:
        """Download the model that recognizes languages, and return its path for `lid=`."""
        return await self._asset("tinylid.bin", True)

    async def _asset(self, key: str, download: bool) -> Path:
        report = self._reporter()
        return await _background(lambda stop: _prepare(self.root, key, download, stop, report))

    async def _bundle(self, model_id: str, download: bool, paragraphs: bool = False) -> ModelFiles:
        if model_id not in {model.id for model in _MODELS}:
            raise ModelError(f"unknown model {model_id!r}; see ModelCache.list()")

        report = self._reporter()

        def load(stop: Event) -> ModelFiles:
            def get(key: str) -> Path:
                return _prepare(self.root, key, download, stop, report)

            return ModelFiles(
                get(model_id),
                get("silero_vad.onnx"),
                get("tinypar.tpar") if paragraphs else None,
            )

        return await _background(load)


async def _local_files(model: ModelFiles, scratch: Path) -> tuple[Path, Path, Path | None]:
    def prepare(stop: Event) -> tuple[Path, Path, Path | None]:
        def path_for(value: PathInput, name: str) -> Path:
            path = Path(value).expanduser()
            if path.suffix.lower() == ".gz":
                dest = scratch / name
                _unpack(path, dest, stop, _LOCAL_LIMIT)
                return dest
            return path

        asr = path_for(model.asr, "asr.tzf")
        vad = path_for(model.vad, "vad.onnx")
        para = (
            path_for(model.paragraphs, "paragraphs.tpar") if model.paragraphs is not None else None
        )
        return asr, vad, para

    return await _background(prepare)

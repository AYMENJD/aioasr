"""Pinned model catalog and on-disk asset management."""

from __future__ import annotations

import asyncio
import errno
import gzip
import hashlib
import json
import logging
import os
import sys
import tempfile
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from importlib.resources import files
from pathlib import Path
from threading import Event
from typing import TYPE_CHECKING, TypedDict

from ._errors import LanguageError, ModelError, ModelNotCachedError
from ._types import PathInput

if TYPE_CHECKING:
    from collections.abc import Callable, Generator
    from typing import TypeVar

    T = TypeVar("T")

_log = logging.getLogger("aioasr")
_BLOCK = 256 * 1024
_LOCAL_LIMIT = 256 * 1024 * 1024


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


def _code(code: str) -> str:
    return code.strip().replace("_", "-").lower()


def _model_for(language: str) -> ModelInfo:
    code = _code(language)
    for info in _MODELS:
        if code in map(_code, info.languages):
            return info
    raise LanguageError(f"no catalog model for {language!r}; see ModelCache.list()")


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


def _fetch(asset: _Asset, output: Path, stop: Event) -> None:
    # Import on download only. Local inference is usable on Python builds without ssl.
    import ssl
    from urllib.request import urlopen

    expected = asset["bytes"]
    digest = hashlib.sha256()
    size = 0
    with (
        urlopen(
            f"{_BASE}/{asset['path']}", timeout=20, context=ssl.create_default_context()
        ) as response,
        output.open("wb") as file,
    ):
        if not response.geturl().lower().startswith("https://"):
            raise ModelError("model download redirected to a non-HTTPS URL")
        while block := response.read(_BLOCK):
            _check(stop)
            size += len(block)
            if size > expected:
                raise ModelError("model download exceeded its pinned size")
            digest.update(block)
            file.write(block)
    if size != expected or digest.hexdigest() != asset["sha256"]:
        raise ModelError(f"downloaded file failed verification: {asset['path']}")


def _prepare(root: Path, key: str, download: bool, stop: Event) -> Path:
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
            with tempfile.TemporaryDirectory(dir=folder, prefix=".download-") as work:
                stage = Path(work)
                _log.info("Downloading %s (%.1f MB) to %s", key, asset["bytes"] / 1e6, root)
                _fetch(asset, stage / "asset.gz", stop)
                digest = _unpack(stage / "asset.gz", stage / name, stop, _LOCAL_LIMIT)
                _check(stop)
                (stage / name).replace(target)
                _mark(target, digest, marker)
        return target
    except (OSError, ImportError, ValueError) as err:
        raise ModelError(f"cannot prepare {name}: {err}") from err


class ModelCache:
    """The folder that downloaded models are kept in.

    Every download is checked against a known SHA-256 before it is used, and processes
    that need the same model wait for one download.

    Args:
        root: Folder for the models. The default is the cache folder of the user.
    """

    def __init__(self, root: PathInput | None = None) -> None:
        self.root = Path(root).expanduser() if root is not None else _default_root()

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
        return await _background(lambda stop: _prepare(self.root, key, download, stop))

    async def _bundle(self, model_id: str, download: bool, paragraphs: bool = False) -> ModelFiles:
        if model_id not in {model.id for model in _MODELS}:
            raise ModelError(f"unknown model {model_id!r}; see ModelCache.list()")

        def load(stop: Event) -> ModelFiles:
            asr = _prepare(self.root, model_id, download, stop)
            vad = _prepare(self.root, "silero_vad.onnx", download, stop)
            paragraph_model = (
                _prepare(self.root, "tinypar.tpar", download, stop) if paragraphs else None
            )
            return ModelFiles(asr, vad, paragraph_model)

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

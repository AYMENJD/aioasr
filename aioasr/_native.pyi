from collections.abc import Awaitable
from pathlib import Path
from typing import TypeAlias

ENGINE_VERSION: int
KERNELS: str

RawWord: TypeAlias = tuple[str, float, float, bool]
RawEvent: TypeAlias = tuple[int, list[RawWord], list[RawWord], float, float]
Reply: TypeAlias = tuple[str, float, bool, list[list[RawWord]], list[RawEvent]]

class Engine:
    @property
    def languages(self) -> list[str]: ...
    @property
    def chunk_ms(self) -> int: ...
    @property
    def threads(self) -> int: ...
    def job(self) -> Job: ...
    def close(self) -> Awaitable[None]: ...

class Job:
    def start(
        self,
        live: bool,
        wav: Path | None,
        rate: int,
        channels: int,
        encoding: str,
        language: str,
        beam: int,
        low_cpu: bool,
        hotwords: tuple[str, ...],
        context: tuple[tuple[str, float], ...],
        score: float,
    ) -> Awaitable[Reply]: ...
    def push(self, pcm: bytes) -> Awaitable[Reply]: ...
    def step(self) -> Awaitable[Reply]: ...
    def finish(self) -> Awaitable[Reply]: ...
    def abort(self) -> None: ...
    def close(self) -> Awaitable[None]: ...

class Identifier:
    def detect(
        self,
        wav: Path | None,
        pcm: bytes | None,
        rate: int,
        channels: int,
        encoding: str,
        candidates: tuple[str, ...],
    ) -> Awaitable[tuple[str, float] | None]: ...

def load(
    asr: Path,
    vad: Path,
    paragraphs: Path | None,
    workers: int,
    threads: int | None,
    max_pending: int,
) -> Awaitable[Engine]: ...
def load_identifier(path: Path, vad: Path) -> Awaitable[Identifier]: ...
def wav_duration(path: Path) -> Awaitable[float]: ...

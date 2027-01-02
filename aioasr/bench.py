"""Measure aioasr on this machine: `aioasr bench speech.wav --language en`."""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import platform
import statistics
import sys
import tempfile
import wave
from collections.abc import Callable, Sequence
from dataclasses import asdict, dataclass
from pathlib import Path
from time import perf_counter

from . import _native
from . import open as open_model
from ._engine import Recognizer
from ._models import ModelCache, ModelFiles
from ._types import Final, Partial, PCMFormat


@dataclass(frozen=True, slots=True)
class Report:
    """What one run measured. Speeds are seconds of audio decoded per second.

    Args:
        system: Operating system and architecture.
        cpu: Processor name, when the system gives one.
        cores: CPUs this process may use.
        kernels: Instruction set the engine picked.
        python: Python version.
        audio: Seconds of audio in the measured recording.
        load_ms: Time to load the model from disk.
        one_thread: File speed on a single thread.
        threads: Threads the default settings use.
        default: File speed with the default settings.
        workers: Recordings decoded at once in the parallel run.
        parallel: Combined speed of the parallel run.
        live_cpu: Share of one core a live stream needs, from 0 to 1.
        first_text: Seconds of audio heard before the first live text.
        loop_delay_ms: Longest delay of the asyncio event loop while decoding.
        memory_mb: Peak memory of the process after the single-recording runs.
        parallel_memory_mb: Peak memory of the process after the parallel run.
    """

    system: str
    cpu: str
    cores: int
    kernels: str
    python: str
    audio: float
    load_ms: float
    one_thread: float
    threads: int
    default: float
    workers: int
    parallel: float
    live_cpu: float
    first_text: float | None
    loop_delay_ms: float
    memory_mb: float | None
    parallel_memory_mb: float | None

    def rows(self) -> list[tuple[str, str]]:
        """Label and value pairs for display."""

        def memory(value: float | None) -> str:
            return f"{value:.0f} MB" if value is not None else "unknown"

        return [
            ("System", self.system),
            ("Processor", f"{self.cpu} ({self.cores} CPUs, {self.kernels})"),
            ("Python", self.python),
            ("Model load", f"{self.load_ms:.0f} ms"),
            ("File, 1 thread", f"{self.one_thread:.0f}x real time"),
            (f"File, {self.threads} threads (default)", f"{self.default:.0f}x real time"),
            (f"{self.workers} files at once", f"{self.parallel:.0f}x real time"),
            ("Live stream", f"{self.live_cpu:.0%} of one core"),
            (
                "First live text",
                f"after {self.first_text:.1f} s of audio" if self.first_text else "none",
            ),
            ("Longest event loop delay", f"{self.loop_delay_ms:.1f} ms"),
            ("Peak memory", memory(self.memory_mb)),
            (f"Peak memory, {self.workers} files", memory(self.parallel_memory_mb)),
        ]

    def markdown(self) -> str:
        """The report as a Markdown table."""
        lines = [f"| {label} | {value} |" for label, value in self.rows()]
        return "\n".join(["| | |", "| --- | --- |", *lines])


def _cores() -> int:
    if sys.platform != "win32" and hasattr(os, "sched_getaffinity"):
        return len(os.sched_getaffinity(0))
    return os.cpu_count() or 1


def _cpu_name() -> str:
    try:
        for line in Path("/proc/cpuinfo").read_text(encoding="utf-8").splitlines():
            if line.startswith("model name"):
                return line.partition(":")[2].strip()
    except OSError:
        pass
    return platform.processor() or platform.machine()


def _peak_memory() -> float | None:
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes

        class Counters(ctypes.Structure):
            _fields_ = (
                ("cb", wintypes.DWORD),
                ("faults", wintypes.DWORD),
                ("peak", ctypes.c_size_t),
                ("rest", ctypes.c_size_t * 7),
            )

        counters = Counters(cb=ctypes.sizeof(Counters))
        kernel = ctypes.WinDLL("kernel32")
        kernel.GetCurrentProcess.restype = wintypes.HANDLE
        query = kernel.K32GetProcessMemoryInfo
        query.argtypes = (wintypes.HANDLE, ctypes.POINTER(Counters), wintypes.DWORD)
        if not query(kernel.GetCurrentProcess(), ctypes.byref(counters), counters.cb):
            return None
        return counters.peak / 1e6
    try:
        import resource
    except ImportError:
        return None
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return peak / 1e6 if sys.platform == "darwin" else peak * 1024 / 1e6


async def _speed(engine: Recognizer, path: Path, seconds: float, runs: int) -> float:
    times = []
    for _ in range(runs):
        start = perf_counter()
        result = await engine.recognize(path)
        times.append(perf_counter() - start)
        if not result.words:
            raise SystemExit("The recording has no recognizable speech.")
    return seconds / statistics.median(times)


async def _loop_delay(stop: asyncio.Event) -> float:
    worst = 0.0
    while not stop.is_set():
        due = perf_counter() + 0.005
        await asyncio.sleep(0.005)
        worst = max(worst, perf_counter() - due)
    return worst


async def _live(engine: Recognizer, pcm: bytes, layout: PCMFormat) -> tuple[float, float | None]:
    size = layout.sample_rate // 10 * layout.frame_bytes
    first = None
    start = perf_counter()
    async with engine.session(format=layout) as session:
        for offset in range(0, len(pcm), size):
            events = await session.send(pcm[offset : offset + size])
            if first is None and any(
                isinstance(event, (Partial, Final)) and event.text for event in events
            ):
                first = (offset + size) / layout.frame_bytes / layout.sample_rate
        await session.finish()
    return perf_counter() - start, first


async def run(
    audio: Path,
    model: ModelFiles | str,
    language: str | None = None,
    *,
    runs: int = 3,
    workers: int | None = None,
) -> Report:
    """Benchmark a 16-bit PCM WAV, repeated to at least one minute.

    Args:
        audio: Recording with speech.
        model: Catalog model ID or local files.
        language: Language to decode. Optional for models with one language.
        runs: File decodings to take the median of.
        workers: Recordings for the parallel run. The default is one per core, up to 8.
    """
    with wave.open(str(audio), "rb") as source:
        if source.getsampwidth() != 2:
            raise SystemExit("The benchmark reads 16-bit PCM WAV files.")
        layout = PCMFormat(source.getframerate(), channels=source.getnchannels())
        pcm = source.readframes(source.getnframes())
    rate = layout.sample_rate * layout.frame_bytes
    clip = pcm
    pcm *= max(1, -(-60 * rate // max(1, len(pcm))))
    seconds = len(pcm) / rate
    workers = workers or min(_cores(), 8)
    with tempfile.TemporaryDirectory(prefix="aioasr-bench-") as folder:
        path = Path(folder) / "speech.wav"
        with wave.open(str(path), "wb") as target:
            target.setnchannels(layout.channels)
            target.setsampwidth(2)
            target.setframerate(layout.sample_rate)
            target.writeframes(pcm)

        start = perf_counter()
        engine = await open_model(model, language=language, threads=1)
        load = perf_counter() - start
        try:
            one = await _speed(engine, path, seconds, runs)
            wall, _ = await _live(engine, pcm, layout)
            _, first = await _live(engine, clip, layout)
        finally:
            await engine.aclose()

        engine = await open_model(model, language=language)
        try:
            stop = asyncio.Event()
            timer = asyncio.create_task(_loop_delay(stop))
            default = await _speed(engine, path, seconds, runs)
            stop.set()
            delay = await timer
            threads = engine.threads
        finally:
            await engine.aclose()
        memory = _peak_memory()

        engine = await open_model(model, language=language, workers=workers, threads=1)
        try:
            start = perf_counter()
            await asyncio.gather(*(engine.recognize(path) for _ in range(workers)))
            parallel = seconds * workers / (perf_counter() - start)
        finally:
            await engine.aclose()
    return Report(
        system=f"{platform.system()} {platform.release()} {platform.machine()}",
        cpu=_cpu_name(),
        cores=_cores(),
        kernels=_native.KERNELS,
        python=platform.python_version(),
        audio=round(seconds, 2),
        load_ms=load * 1000,
        one_thread=one,
        threads=threads,
        default=default,
        workers=workers,
        parallel=parallel,
        live_cpu=wall / seconds,
        first_text=first,
        loop_delay_ms=delay * 1000,
        memory_mb=memory,
        parallel_memory_mb=_peak_memory(),
    )


def main(
    argv: Sequence[str] | None = None,
    prog: str = "python -m aioasr.bench",
    on_progress: Callable[[str, int, int], None] | None = None,
) -> None:
    """Command line entry point."""
    parser = argparse.ArgumentParser(prog=prog, description="Measure aioasr on this machine.")
    parser.add_argument("audio", type=Path, help="16-bit PCM WAV with speech")
    parser.add_argument("-l", "--language", help="language to decode, such as en")
    parser.add_argument("--model", help="catalog model ID (default: chosen by --language)")
    parser.add_argument("--asr", type=Path, help="local recognizer file, with --vad")
    parser.add_argument("--vad", type=Path, help="local voice detection file, with --asr")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--workers", type=int, help="files in the parallel run")
    form = parser.add_mutually_exclusive_group()
    form.add_argument("--json", action="store_true")
    form.add_argument("--markdown", action="store_true")
    args = parser.parse_args(argv)
    if (args.asr is None) != (args.vad is None):
        parser.error("--asr and --vad go together")
    if args.runs < 1 or (args.workers is not None and not 1 <= args.workers <= 64):
        parser.error("--runs must be positive and --workers from 1 to 64")

    async def measure() -> Report:
        if args.asr is not None:
            model = ModelFiles(args.asr, args.vad)
        elif args.model or args.language:
            # Fetch before timing the load.
            cache = ModelCache(on_progress=on_progress)
            if args.model:
                model = await cache.download(args.model)
            else:
                model = await cache._for_language(args.language)
        else:
            parser.error("pass --language, --model or --asr and --vad")
        return await run(args.audio, model, args.language, runs=args.runs, workers=args.workers)

    report = asyncio.run(measure())
    if args.json:
        print(json.dumps(asdict(report), indent=2))
    elif args.markdown:
        print(report.markdown())
    else:
        width = max(len(label) for label, _ in report.rows())
        for label, value in report.rows():
            print(f"{label:<{width}}  {value}")


if __name__ == "__main__":
    main()

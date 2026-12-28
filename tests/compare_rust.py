"""Compare installed aioasr and direct Rust on the same 16 kHz mono WAV."""

import argparse
import asyncio
import json
import math
import platform
import statistics
import subprocess
import tempfile
import wave
from pathlib import Path
from time import perf_counter

import aioasr as asr


def stats(samples: list[float]) -> dict[str, float]:
    ordered = sorted(samples)
    return {
        "median_ms": round(statistics.median(ordered) * 1000, 3),
        "p95_ms": round(ordered[math.ceil(0.95 * len(ordered)) - 1] * 1000, 3),
    }


async def measure(args: argparse.Namespace, path: Path, pcm: bytes) -> dict[str, object]:
    files = asr.ModelFiles(args.asr, args.vad)
    opts = asr.DecodeOptions(beam=args.beam)
    layout = asr.PCMFormat(16000)
    init = perf_counter()
    duration = len(pcm) / 32000
    async with asr.open(
        files, language=args.language, workers=args.workers, threads=args.threads
    ) as engine:
        load_ms = (perf_counter() - init) * 1000
        reference = await engine.recognize(path, options=opts)
        if not reference.words:
            raise RuntimeError("Benchmark input contains no recognized speech.")
        timings = []
        lag: list[float] = []
        stop = asyncio.Event()

        async def heartbeat() -> None:
            while not stop.is_set():
                expected = perf_counter() + 0.005
                await asyncio.sleep(0.005)
                lag.append(max(0.0, perf_counter() - expected))

        timer = asyncio.create_task(heartbeat())
        try:
            for _ in range(args.runs):
                start = perf_counter()
                result = await engine.recognize(path, options=opts)
                timings.append(perf_counter() - start)
                assert result.text == reference.text
            start = perf_counter()
            simultaneous = await asyncio.gather(
                *(engine.recognize(path, options=opts) for _ in range(args.concurrent))
            )
            concurrent_s = perf_counter() - start
            assert all(result.text == reference.text for result in simultaneous)
        finally:
            stop.set()
            await timer

        first_audio = None
        first_wall = None
        chunk_times = []
        chunk_bytes = 3200
        async with engine.session(
            format=layout, options=asr.LiveOptions(beam=args.beam)
        ) as session:
            live_start = perf_counter()
            for offset in range(0, len(pcm), chunk_bytes):
                start = perf_counter()
                block = pcm[offset : offset + chunk_bytes]
                events = await session.send(block)
                chunk_times.append(perf_counter() - start)
                if first_audio is None and any(
                    isinstance(event, (asr.Partial, asr.Final)) and event.text for event in events
                ):
                    first_audio = (offset + len(block)) / 32000
                    first_wall = (perf_counter() - live_start) * 1000
            await session.finish()

    file_timing = stats(timings)
    speed = duration / statistics.median(timings)
    return {
        "platform": platform.platform(),
        "python": platform.python_version(),
        "engine_version": asr.ENGINE_VERSION,
        "language": args.language,
        "threads": args.threads,
        "workers": args.workers,
        "beam": args.beam,
        "duration_s": round(duration, 3),
        "runs": args.runs,
        "words": len(reference.words),
        "text_prefix": reference.text[:145],
        "model_load_ms": round(load_ms, 3),
        "file_ms": file_timing,
        "file_realtime_multiple": round(speed, 2),
        "asyncio_timer_jitter": stats(lag),
        "concurrent_files": args.concurrent,
        "concurrent_wall_ms": round(concurrent_s * 1000, 3),
        "aggregate_realtime_multiple": round(duration * args.concurrent / concurrent_s, 2),
        "live_chunk": stats(chunk_times),
        "first_text_audio_s": first_audio,
        "first_text_wall_ms_unpaced": round(first_wall, 3) if first_wall is not None else None,
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--asr", type=Path, required=True)
    parser.add_argument("--vad", type=Path, required=True)
    parser.add_argument("--audio", type=Path, default=Path("tests/fixtures/speech.wav"))
    parser.add_argument("--language", default="en")
    parser.add_argument("--rust", type=Path)
    parser.add_argument("--threads", type=int, default=1)
    parser.add_argument("--workers", type=int, default=1)
    parser.add_argument("--beam", type=int, default=4)
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("--repeat", type=int, default=12)
    parser.add_argument("--concurrent", type=int, default=4)
    args = parser.parse_args()
    if min(args.repeat, args.runs, args.concurrent) < 1:
        parser.error("repeat, runs and concurrent must be positive")
    with wave.open(str(args.audio), "rb") as source:
        if (source.getnchannels(), source.getsampwidth(), source.getframerate()) != (1, 2, 16000):
            parser.error("expected a mono 16 kHz signed 16-bit WAV")
        pcm = source.readframes(source.getnframes()) * args.repeat
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "benchmark.wav"
        with wave.open(str(path), "wb") as target:
            target.setparams((1, 2, 16000, 0, "NONE", ""))
            target.writeframes(pcm)
        result = asyncio.run(measure(args, path, pcm))
        if args.rust is not None:
            output = subprocess.check_output(
                [
                    str(args.rust.resolve()),
                    str(args.asr),
                    str(args.vad),
                    str(path),
                    args.language,
                    str(args.threads),
                    str(args.beam),
                    str(args.runs),
                ],
                text=True,
            )
            rows = [row.split() for row in output.splitlines()]
            times = [float(row[0]) for row in rows]
            assert all(int(row[1]) == result["words"] for row in rows)
            result["direct_rust_file_ms"] = stats(times)
            result["direct_rust_realtime_multiple"] = round(
                len(pcm) / 32000 / statistics.median(times), 2
            )
        print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()

"""Measure the numbers of the documentation:

python docs/snippets/speed.py RECORDINGS --asr FILE --vad FILE --tinyasr FOLDER

RECORDINGS is a folder of long recordings with English speech, as 16 kHz mono 16-bit WAV. The
numbers in the docs are from 12 chapters of LibriSpeech dev-clean-2, each by another speaker.
FOLDER has the source of the original tinyasr, which is built and measured beside aioasr.

It needs Linux, for `taskset`, and writes speed.json next to this file. The setups run
in turns, and the middle value counts. For 37 minutes of speech, three rounds take about an
hour, and `--rounds 1` a third of that.
"""

import argparse
import asyncio
import json
import os
import resource
import statistics
import subprocess
import sys
import tempfile
import wave
from pathlib import Path
from time import perf_counter, sleep

HERE = Path(__file__)
OUTPUT = HERE.with_name("speed.json")
# One core means one hardware thread, like the smallest server
ONE = ("taskset", "-c", "2")
# name, note, workers, threads, prefix, instruction set for aioasr, for tinyasr
SETUPS = {
    "all": ("All cores", "8 recordings at once", 8, 1, (), "", ""),
    "default": ("Default settings", "4 threads", 1, 4, (), "", ""),
    "one": ("One core", "AVX2 and VNNI", 1, 1, ONE, "", ""),
    "avx": ("One core", "without AVX2", 1, 1, ONE, "avx", "avx"),
    "old": ("One core", "without AVX", 1, 1, ONE, "ssse3", "sse2"),
}
CARGO = """[package]
name = "tinyasr-speed"
version = "0.0.0"
edition = "2024"

[[bin]]
name = "tinyasr-speed"
path = {source}

[dependencies]
tinyasr = {{ path = {engine} }}

[profile.release]
lto = "thin"
codegen-units = 1

[workspace]
"""


def build(engine: Path, folder: str) -> Path:
    source = json.dumps(str(HERE.with_name("tinyasr.rs").resolve()))
    manifest = Path(folder) / "Cargo.toml"
    manifest.write_text(CARGO.format(source=source, engine=json.dumps(str(engine.resolve()))))
    target = Path(folder) / "target"
    command = ["cargo", "build", "--release", "--manifest-path", manifest, "--target-dir", target]
    subprocess.run(command, check=True)
    return target / "release/tinyasr-speed"


async def work(args: argparse.Namespace) -> None:
    """One measurement of aioasr, in a process of its own."""
    import aioasr as asr

    start = perf_counter()
    engine = await asr.open(
        asr.ModelFiles(args.asr, args.vad),
        language="en",
        workers=args.work[0],
        threads=args.work[1],
    )
    load = perf_counter() - start
    if args.live:
        start = perf_counter()
        for path in args.recordings:
            with wave.open(str(path)) as source:
                async with engine.session(format=asr.PCMFormat(16000)) as session:
                    while block := source.readframes(1600):
                        await session.send(block)
                    await session.finish()
        words = 0
    else:
        start = perf_counter()
        if args.work[0] == 1:
            results = [await engine.recognize(path) for path in args.recordings]
        else:
            results = await asyncio.gather(*map(engine.recognize, args.recordings))
        words = sum(len(result.words) for result in results)
    seconds = perf_counter() - start
    await engine.aclose()
    memory = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * 1024 / 1e6
    print(json.dumps({"seconds": seconds, "words": words, "load": load, "memory": memory}))


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("recordings", type=Path, nargs="+")
    parser.add_argument("--asr", type=Path, required=True)
    parser.add_argument("--vad", type=Path, required=True)
    parser.add_argument("--tinyasr", type=Path)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--work", type=int, nargs=2, help=argparse.SUPPRESS)
    parser.add_argument("--live", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.work:
        asyncio.run(work(args))
        return
    if args.tinyasr is None:
        parser.error("--tinyasr is needed")

    # The longest first, so that no setup waits for a long recording at the end
    files = sorted(args.recordings[0].glob("*.wav"), key=lambda path: -path.stat().st_size)
    if not files:
        parser.error("no .wav files in the folder")
    models = ["--asr", args.asr, "--vad", args.vad]

    def length(paths: list[Path]) -> float:
        return sum(path.stat().st_size - 44 for path in paths) / 32000

    def call(command: list, level: str = "") -> dict:
        sleep(2)
        env = os.environ | ({"TINYASR_X86": level} if level else {})
        print(*command[:12], file=sys.stderr, flush=True)
        done = subprocess.run(command, env=env, check=True, stdout=subprocess.PIPE, text=True)
        return json.loads(done.stdout)

    runs: dict[str, list[dict]] = {}
    with tempfile.TemporaryDirectory() as folder:
        original = build(args.tinyasr, folder)
        for turn in range(args.rounds):
            for name, (_, _, workers, threads, pin, ours, theirs) in SETUPS.items():
                size = [str(workers), str(threads)]
                python = [*pin, sys.executable, HERE, *models, "--work", *size]
                pair = [
                    (name, [*python, "--", *files], ours),
                    (
                        f"{name}/tinyasr",
                        [*pin, original, args.asr, args.vad, *size, *files],
                        theirs,
                    ),
                ]
                for key, command, level in pair if turn % 2 else reversed(pair):
                    runs.setdefault(key, []).append(call(command, level))
                if pin:  # A live speaker, on the two shortest
                    command = [*python, "--live", "--", *files[-2:]]
                    runs.setdefault(f"{name}/live", []).append(call(command, ours))
            bench = [sys.executable, "-m", "aioasr.bench", files[len(files) // 2], *models]
            runs.setdefault("bench", []).append(call([*bench, "--language", "en", "--json"]))

    print(json.dumps(runs), file=sys.stderr)

    def value(name: str, key: str) -> float:
        return statistics.median(run[key] for run in runs[name])

    def speed(name: str) -> float:
        return length(files) / value(name, "seconds")

    def live(name: str) -> str:
        return f"{value(f'{name}/live', 'seconds') / length(files[-2:]) * 100:.0f}"

    from aioasr.bench import Report

    sample = runs["bench"][0]
    middle = {
        key: type(v)(value("bench", key)) if isinstance(v, int | float) else v
        for key, v in sample.items()
    }
    report = Report(**middle).rows()
    cpu = sample["cpu"].replace("(R)", "").replace("(TM)", "").removeprefix("12th Gen ")
    old = json.loads(OUTPUT.read_text(encoding="utf-8")) if OUTPUT.exists() else {}
    data = {
        "machine": f"a laptop with an {cpu}",
        "setups": [
            {"id": key, "name": name, "note": note, "speed": speed(key),
             "tinyasr": speed(f"{key}/tinyasr")}
            for key, (name, note, *_) in SETUPS.items()
        ],
        "values": {
            **{
                key: old.get("values", {}).get(key, "?")
                for key in ("wer", "corpus_minutes", "files")
            },
            "recordings": len(files),
            "recordings_minutes": f"{length(files) / 60:.0f}",
            "recordings_from": f"{length(files[-1:]) / 60:.1f}",
            "recordings_to": f"{length(files[:1]) / 60:.0f}",
            "memory": f"{round(value('one', 'memory'), -1):.0f}",
            "parallel_workers": SETUPS["all"][2],
            "parallel_memory": f"{round(value('all', 'memory'), -1):.0f}",
            "load": f"{round(value('one', 'load') * 1000, -1):.0f}",
            "live_cpu": live("one"),
            "live_cpu_old": live("old"),
            "live_cpu_avx": live("avx"),
            "delay": f"{value('bench', 'loop_delay_ms'):.1f}",
            "gain": f"{speed('default') / speed('one'):.1f}",
            "report": "\n".join(f"{label:<26}  {text}" for label, text in report),
        },
    }  # fmt: skip
    OUTPUT.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print(OUTPUT.read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()

"""Measure the numbers of the documentation: python docs/snippets/speed.py --asr FILE --vad FILE

It needs Linux, for `taskset`, and writes speed.json next to this file. Every setup runs
three times, in turns, and the middle value counts.
"""

import argparse
import json
import os
import statistics
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).parents[2]
OUTPUT = Path(__file__).with_name("speed.json")
ONE = ("--workers", "1")
SETUPS = {
    "all": ({}, ()),
    "one": ({}, ONE),
    "avx": ({"TINYASR_X86": "avx"}, ONE),
    "old": ({"TINYASR_X86": "ssse3"}, ONE),
}


def measure(args: argparse.Namespace, name: str) -> dict:
    env, extra = SETUPS[name]
    # One core means one hardware thread, like the smallest server
    pin = ["taskset", "-c", "2"] if extra else []
    command = [*pin, sys.executable, "-m", "aioasr.bench", ROOT / "tests/fixtures/speech.wav"]
    command += ["--asr", args.asr, "--vad", args.vad, "--language", "en", "--runs", "5", "--json"]
    done = subprocess.run(
        [*command, *extra], env=os.environ | env, check=True, capture_output=True, text=True
    )
    return json.loads(done.stdout)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--asr", type=Path, required=True)
    parser.add_argument("--vad", type=Path, required=True)
    parser.add_argument("--reports", type=Path, help="folder with earlier NAME_1.json to _3.json")
    args = parser.parse_args()

    runs = {name: [] for name in SETUPS}
    for turn in (1, 2, 3):
        for name in SETUPS:
            if args.reports:
                file = args.reports / f"{name}_{turn}.json"
                runs[name].append(json.loads(file.read_text(encoding="utf-8")))
            else:
                runs[name].append(measure(args, name))

    def value(name: str, key: str) -> float:
        return statistics.median(run[key] for run in runs[name])

    sample = runs["all"][0]
    everything = {key: value("all", key) for key, v in sample.items() if not isinstance(v, str)}
    threads, workers = int(value("all", "threads")), int(value("all", "workers"))

    from aioasr.bench import Report

    report = Report(**{**sample, **everything, "threads": threads, "workers": workers}).rows()
    cpu = sample["cpu"].replace("(R)", "").replace("(TM)", "").removeprefix("12th Gen ")
    old = json.loads(OUTPUT.read_text(encoding="utf-8")) if OUTPUT.exists() else {}
    data = {
        "machine": f"a laptop with an {cpu}",
        "setups": [
            {"id": "all", "name": "All cores", "note": f"{workers} recordings at once",
             "speed": value("all", "parallel")},
            {"id": "default", "name": "Default settings", "note": f"{threads} threads",
             "speed": value("all", "default")},
            {"id": "one", "name": "One core", "note": "AVX2 and VNNI",
             "speed": value("one", "one_thread")},
            {"id": "avx", "name": "One core", "note": "without AVX2",
             "speed": value("avx", "one_thread")},
            {"id": "old", "name": "One core", "note": "without AVX",
             "speed": value("old", "one_thread")},
        ],
        "values": {
            **{
                key: old.get("values", {}).get(key, "?")
                for key in ("wer", "corpus_minutes", "files")
            },
            "memory": f"{round(value('one', 'memory_mb'), -1):.0f}",
            "parallel_workers": workers,
            "parallel_memory": f"{round(value('all', 'parallel_memory_mb'), -1):.0f}",
            "load": f"{round(value('one', 'load_ms'), -1):.0f}",
            "live_cpu": f"{value('all', 'live_cpu') * 100:.0f}",
            "live_cpu_old": f"{value('old', 'live_cpu') * 100:.0f}",
            "live_cpu_avx": f"{value('avx', 'live_cpu') * 100:.0f}",
            "delay": f"{value('all', 'loop_delay_ms'):.1f}",
            "gain": f"{value('all', 'default') / value('all', 'one_thread'):.1f}",
            "report": "\n".join(f"{label:<26}  {text}" for label, text in report),
        },
    }  # fmt: skip
    OUTPUT.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print(OUTPUT.read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()

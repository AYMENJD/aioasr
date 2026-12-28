"""Record what the home page plays: python docs/snippets/record.py clip.wav

The clip is a 16-bit mono WAV of the file in docs/pages/assets/demo.
"""

import array
import asyncio
import json
import sys
import wave
from pathlib import Path

import aioasr as asr

BARS = 110


async def record(path: Path) -> dict:
    with wave.open(str(path), "rb") as file:
        layout = asr.PCMFormat(file.getframerate())
        pcm = file.readframes(file.getnframes())
    samples = array.array("h", pcm)
    size = len(samples) / BARS
    peaks = [
        max(map(abs, samples[int(i * size) : int((i + 1) * size)])) / 32768 for i in range(BARS)
    ]
    live, shown = [], ""
    async with asr.open(language="en") as speech:
        talk = await speech.recognize(path)
        step = layout.sample_rate // 10 * layout.frame_bytes
        async with speech.session(format=layout) as session:
            for start in range(0, len(pcm), step):
                for event in await session.send(pcm[start : start + step]):
                    if event.text and event.text != shown:
                        shown = event.text
                        at = (start + step) / layout.frame_bytes / layout.sample_rate
                        live.append([round(at, 2), event.kind, event.text])
            live += [
                [round(talk.duration, 2), e.kind, e.text] for e in await session.finish() if e.text
            ]
    return {
        "duration": round(talk.duration, 2),
        "peaks": [round(peak / max(peaks), 2) for peak in peaks],
        "words": [[w.text, round(w.start, 2), round(w.end, 2), w.join] for w in talk.words],
        "live": live,
        "srt": talk.to_srt(),
    }


if __name__ == "__main__":
    data = asyncio.run(record(Path(sys.argv[1])))
    Path(__file__).with_name("demo.json").write_text(
        json.dumps(data, ensure_ascii=False), encoding="utf-8"
    )

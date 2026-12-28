import asyncio
import sys
from pathlib import Path

import aioasr as asr


async def write(speech: asr.Recognizer, path: Path):
    try:
        text = await speech.text(path)
    except asr.AudioError as error:
        print("Skipped", error)
        return
    path.with_suffix(".txt").write_text(text, encoding="utf-8")
    print(f"{path.name}: {len(text)} characters")


async def main(folder: Path):
    # Four recordings at the same time, and the model is in memory only once
    async with asr.open(language="en", workers=4) as speech:
        await asyncio.gather(*(write(speech, path) for path in sorted(folder.glob("*.wav"))))


if len(sys.argv) != 2:
    sys.exit("Usage: python folder.py recordings/")

asyncio.run(main(Path(sys.argv[1])))

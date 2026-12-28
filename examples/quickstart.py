import asyncio
from pathlib import Path

import aioasr as asr


async def main():
    # Load the model once and use it for all your recordings
    async with asr.open(language="en") as speech:
        talk = await speech.recognize("talk.wav")

    print(talk.text)

    for word in talk.words:
        print(f"{word.start:.2f} to {word.end:.2f}: {word.text}")

    Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")


asyncio.run(main())

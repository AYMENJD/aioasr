import asyncio
from pathlib import Path

import aioasr as asr


async def main():
    talk = await asr.recognize("talk.wav", language="en")

    print(talk.text)

    for word in talk.words:
        print(f"{word.start:.2f} to {word.end:.2f}: {word.text}")

    Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")


asyncio.run(main())

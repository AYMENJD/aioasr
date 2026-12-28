import asyncio
from pathlib import Path

import aioasr as asr


async def main():
    async with asr.open(language="en") as speech:
        talk = await speech.recognize("talk.wav")

    Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")
    Path("talk.vtt").write_text(talk.to_vtt(), encoding="utf-8")


asyncio.run(main())

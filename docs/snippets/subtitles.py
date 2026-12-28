import asyncio
from pathlib import Path

import aioasr as asr


async def main():
    talk = await asr.recognize("talk.wav", language="en")

    Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")
    Path("talk.vtt").write_text(talk.to_vtt(), encoding="utf-8")


asyncio.run(main())

import asyncio
import sys
from pathlib import Path

import aioasr as asr


async def main(video: Path):
    talk = await asr.recognize(video, language="en")

    subtitles = video.with_suffix(".srt")
    subtitles.write_text(talk.to_srt(), encoding="utf-8")
    print(f"{subtitles}: {len(talk.words)} words")


if len(sys.argv) != 2:
    sys.exit("Usage: python subtitles.py talk.mp4")

asyncio.run(main(Path(sys.argv[1])))

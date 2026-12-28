import asyncio
import sys
import tempfile
from pathlib import Path

import aioasr as asr


async def main(video: Path):
    with tempfile.TemporaryDirectory() as folder:
        sound = Path(folder) / "sound.wav"
        ffmpeg = await asyncio.create_subprocess_exec(
            *("ffmpeg", "-nostdin", "-v", "error", "-i", video),
            *("-vn", "-ac", "1", "-ar", "16000", sound),
        )
        if await ffmpeg.wait():
            sys.exit(f"ffmpeg cannot read {video}")

        talk = await asr.recognize(sound, language="en")

    subtitles = video.with_suffix(".srt")
    subtitles.write_text(talk.to_srt(), encoding="utf-8")
    print(f"{subtitles}: {len(talk.words)} words")


if len(sys.argv) != 2:
    sys.exit("Usage: python subtitles.py talk.mp4")

asyncio.run(main(Path(sys.argv[1])))

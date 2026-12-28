# Examples

Whole programs to read and run. Install aioasr first with `pip install aioasr`. There are smaller pieces to copy in the [recipes](https://aioasr.pages.dev/guides/recipes/).

| File | What it does |
| --- | --- |
| [quickstart.py](quickstart.py) | Prints the text of `talk.wav` and the time of every word, and writes subtitles. |
| [voicebot.py](voicebot.py) | A Telegram bot that answers voice messages with their text. Needs [Pytdbot](https://github.com/pytdbot/client), a bot token, an API key and ffmpeg. |
| [microphone.py](microphone.py) | Shows what you say while you are speaking. Needs [sounddevice](https://python-sounddevice.readthedocs.io). |
| [subtitles.py](subtitles.py) | Writes the subtitles of a video: `python subtitles.py talk.mp4`. Needs ffmpeg. |
| [folder.py](folder.py) | Writes the text of every WAV file in a folder, four at a time: `python folder.py recordings/`. |

They all listen for English. Change `language="en"` to one of the [73 languages](https://aioasr.pages.dev/guides/languages/).

<div align="center">

[![aioasr, speech to text in async Python](https://raw.githubusercontent.com/AYMENJD/aioasr/main/docs/pages/assets/brand/readme.svg)](https://aioasr.pages.dev)
[![Buy me a cup of Gram](https://raw.githubusercontent.com/AYMENJD/aioasr/main/docs/pages/assets/brand/readme-button.svg)](https://cupofgram.pages.dev/donate?a=UQCeySURtYxvqF2jNXlsFrXuTEqPjJhGx8uoev6tUbD_HELL&n=AYMEN&t=3&c=You+deserve+a+Cup+of+Gram+for+aioasr%21)

[![Version](https://img.shields.io/pypi/v/aioasr?style=flat&labelColor=21101a&color=ff5c7a&logo=pypi&logoColor=white)](https://pypi.org/project/aioasr)
[![Python versions](https://img.shields.io/pypi/pyversions/aioasr?style=flat&labelColor=21101a&color=ff5c7a&logo=python&logoColor=white&label=Python)](https://pypi.org/project/aioasr)
[![Downloads](https://img.shields.io/pepy/dt/aioasr?style=flat&labelColor=21101a&color=ff5c7a&logo=pypi&logoColor=white)](https://pypi.org/project/aioasr)
[![Tests](https://img.shields.io/github/actions/workflow/status/AYMENJD/aioasr/tests.yml?branch=main&style=flat&labelColor=21101a&logo=github&logoColor=white&label=Tests)](https://github.com/AYMENJD/aioasr/actions/workflows/tests.yml)
[![Documentation](https://img.shields.io/badge/Documentation-ff5c7a?style=flat)](https://aioasr.pages.dev)

</div>

aioasr turns speech into text in async **Python**. It runs on your own machine, without a GPU or an API key, and is powered by [**tinyasr**](https://github.com/dkaraush/tinyasr), a speech engine written in Rust.

## Features

- **Fast**: One laptop core writes down a minute of speech in about a second
- **Small**: A Python process with a loaded model takes about 110 MB, so it fits on a cheap server
- **Private**: The audio never leaves your machine, and after the first download it works offline
- **Live**: Show the text while someone is still speaking
- **73 languages**: Name one, or let it be detected
- **Timed**: Every word has its time, and `to_srt()` and `to_vtt()` write subtitles
- **Asynchronous**: Your event loop stays free, and one model serves many recordings at once
- **Command line**: `aioasr talk.mp4 -l en -o talk.srt` works without writing Python
- **Well-typed**: Complete type information, so your editor can help you
- **Runs everywhere**: Ready-made for Linux, Alpine, macOS and Windows, on Intel, AMD and ARM, and quick on old processors too

## Requirements

- Python 3.10+
- [ffmpeg](https://ffmpeg.org/download.html), only for MP3, OGG, M4A and video. WAV files work without it.

## Installation

You can install aioasr using pip:

```bash
pip install --upgrade aioasr
```

You could also install the development version using the following command:

```bash
pip install --upgrade --pre aioasr
```

There is nothing to compile, and it has no dependencies.

## Quick start

```python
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
```

```text
Under certain conditions, you may hear the roar of the water rushing from the rock ...
0.56 to 0.64: Under
0.92 to 1.04: certain
1.28 to 1.72: conditions,
...
```

And `talk.srt` is ready for any video player:

```text
1
00:00:00,560 --> 00:00:05,200
Under certain conditions, you may hear the
roar of the water rushing from the rock
```

The first run downloads the model of your language, about 30 to 40 MB, and [keeps it on your disk](https://aioasr.pages.dev/guides/models/).

## Telegram bot

This bot answers every voice message with its text. It uses [Pytdbot](https://github.com/pytdbot/client), which you install with `pip install "pytdbot[tdjson]"`, and ffmpeg:

```python
import asyncio

import aioasr as asr
from pytdbot import Client, types

client = Client(
    token="TOKEN",  # Your bot token from @BotFather
    api_id=0,  # From https://my.telegram.org/apps
    api_hash="API_HASH",
    files_directory="BotDB",  # Path where to store TDLib files
    database_encryption_key="1234voicebot$",
)


async def decode(path: str) -> asr.PCM:
    # Voice messages are OGG files, ffmpeg turns them into plain samples
    ffmpeg = await asyncio.create_subprocess_exec(
        *("ffmpeg", "-nostdin", "-v", "error", "-i", path),
        *("-ac", "1", "-ar", "16000", "-f", "s16le", "-"),
        stdout=asyncio.subprocess.PIPE,
    )
    samples, _ = await ffmpeg.communicate()
    return asr.PCM(samples, format=asr.PCMFormat(16_000))


async def main():
    # The model is loaded once and shared by all chats
    async with asr.open(language="en", workers=2) as speech:

        @client.on_message()
        async def write_down(c: Client, message: types.Message):
            if not isinstance(message.content, types.MessageVoiceNote):
                return

            async with message.action("typing"):
                file = await message.download()
                if not file:  # An error from Telegram
                    return
                text = await speech.text(await decode(file.path))

            await message.reply_text(text[:4096] or "I can't hear anyone in there 🤔")

        await client.run()


asyncio.run(main())
```

## More examples

| Example | What it does |
| --- | --- |
| [microphone.py](https://github.com/AYMENJD/aioasr/blob/main/examples/microphone.py) | Shows what you say while you are speaking |
| [subtitles.py](https://github.com/AYMENJD/aioasr/blob/main/examples/subtitles.py) | Writes the subtitles of a video |
| [folder.py](https://github.com/AYMENJD/aioasr/blob/main/examples/folder.py) | Writes the text of a whole folder, four recordings at a time |
| [Web page](https://aioasr.pages.dev/guides/web/) | Writes down what visitors say into their browser |

The [documentation](https://aioasr.pages.dev) has guides for all of it, [recipes](https://aioasr.pages.dev/guides/recipes/) and the [API reference](https://aioasr.pages.dev/reference/).

## Command line

```bash
aioasr talk.wav -l en               # Print the text
aioasr talk.mp4 -l en -o talk.srt   # Write subtitles
aioasr *.mp3 -l en -o texts/ -w 4   # Many files, four at once
aioasr models                       # List the models and their languages
```

[Command line](https://aioasr.pages.dev/guides/command-line/) lists all options.

## Speed

| Setup                           | Speed |
| ------------------------------- | ----- |
| All cores, 8 recordings at once | 206x  |
| Default settings, 4 threads     | 115x  |
| One core, AVX2 and VNNI         | 66x   |
| One core, without AVX2          | 32x   |
| One core, without AVX           | 24x   |

At `60x`, an hour of speech takes one minute. Measured on a laptop with an Intel Core i5-12450H, and [explained in the docs](https://aioasr.pages.dev/guides/performance/). See how fast yours is:

```bash
aioasr bench talk.wav -l en
```

## Thanks to

- You for viewing or using this project.

- [@dkaraush](https://github.com/dkaraush) for creating [tinyasr](https://github.com/dkaraush/tinyasr), the engine inside aioasr, and [its speech models](https://huggingface.co/TelegramMessenger/TinyASR).

## License

GPL-3.0-or-later [License](https://github.com/AYMENJD/aioasr/blob/main/LICENSE)

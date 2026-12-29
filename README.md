<div align="center">

[![aioasr, speech to text in async Python](https://raw.githubusercontent.com/AYMENJD/aioasr/main/docs/pages/assets/brand/readme.svg)](https://aioasr.pages.dev)
[![Buy me a cup of Gram](https://raw.githubusercontent.com/AYMENJD/aioasr/main/docs/pages/assets/brand/readme-button.svg)](https://cupofgram.pages.dev/donate?a=UQCeySURtYxvqF2jNXlsFrXuTEqPjJhGx8uoev6tUbD_HELL&n=AYMEN&t=3&c=You+deserve+a+Cup+of+Gram+for+aioasr%21)

[![Version](https://img.shields.io/pypi/v/aioasr?style=flat&labelColor=21101a&color=ff5c7a&logo=pypi&logoColor=white)](https://pypi.org/project/aioasr)
[![Python versions](https://img.shields.io/pypi/pyversions/aioasr?style=flat&labelColor=21101a&color=ff5c7a&logo=python&logoColor=white&label=Python)](https://pypi.org/project/aioasr)
[![Downloads](https://img.shields.io/pepy/dt/aioasr?style=flat&labelColor=21101a&color=ff5c7a&logo=pypi&logoColor=white)](https://pypi.org/project/aioasr)
[![Documentation](https://img.shields.io/badge/Documentation-ff5c7a?style=flat)](https://aioasr.pages.dev)

</div>

aioasr is a fast, lightweight async **speech-to-text** library for **Python**, powered by [**tinyasr**](https://github.com/dkaraush/tinyasr). It runs on your own machine, without a GPU or an API key.

## Features

- **Fast**: A minute of speech takes 1.4 seconds on one laptop core
- **Lightweight**: A 2 MB package without dependencies, and about 130 MB of memory
- **Private**: The audio never leaves your machine, and it works offline after the first download
- **Any recording**: MP3, OGG, M4A, FLAC, WAV and videos, without ffmpeg
- **Live**: Text appears while someone is speaking
- **73 languages**: Name one, or let it be detected
- **Timed**: The time of every word, and subtitles as SRT or VTT
- **Asynchronous**: One model serves many recordings, and your event loop stays free
- **Command line**: `aioasr talk.mp4 -l en -o talk.srt`, no Python needed
- **Well-typed**: Complete type information for your editor
- **Cross-platform**: Linux, Alpine, macOS and Windows, on Intel, AMD and ARM

## Requirements

- Python 3.10+

## Installation

You can install aioasr using pip:

```bash
pip install --upgrade aioasr
```

## Quick start

```python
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

> Only one recording? `await asr.text("talk.wav", language="en")` does it in one line. It loads the model on every call, so in a bot or a server keep one `asr.open()` for the whole program, like the bot below.

## Telegram bot

This bot answers every voice message with its text. It uses [Pytdbot](https://github.com/pytdbot/client), which you install with `pip install "pytdbot[tdjson]"`:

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

# Loaded once, with the first voice message, and shared by all chats
speech = asr.open(language="en", workers=2)


@client.on_message()
async def write_down(c: Client, message: types.Message):
    if not isinstance(message.content, types.MessageVoiceNote):
        return

    async with message.action("typing"):
        file = await message.download()
        if not file:  # An error from Telegram
            return
        text = await speech.text(file.path)

    await message.reply_text(text[:4096] or "I can't hear anyone in there 🤔")


asyncio.run(client.run())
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

aioasr runs the same models as tinyasr, faster and with the same accuracy:

| Setup                           | aioasr  | tinyasr |
| ------------------------------- | ------- | ------- |
| All cores, 8 recordings at once | 118x    | 111x    |
| Default settings, 4 threads     | 74x     | 70x     |
| One core, AVX2 and VNNI         | **43x** | 38x     |
| One core, without AVX2          | 15x     | 15x     |
| One core, without AVX           | **12x** | 6x      |

At `60x`, an hour of speech takes one minute. Measured with audiobooks on an Intel Core i5-12450H laptop, ARM is not compared yet. [How it was measured](https://aioasr.pages.dev/guides/performance/).

Try it on your machine:

```bash
aioasr bench talk.wav -l en
```

## Thanks to

- You for viewing or using this project.

- [@dkaraush](https://github.com/dkaraush) for creating [tinyasr](https://github.com/dkaraush/tinyasr), the engine inside aioasr, and [its speech models](https://huggingface.co/TelegramMessenger/TinyASR).

- [Symphonia](https://github.com/pdeljanov/Symphonia), which reads the audio and video files, and [Opus](https://opus-codec.org), whose reference code our own Opus decoder follows.

## License

Apache 2.0 [License](https://github.com/AYMENJD/aioasr/blob/main/LICENSE)

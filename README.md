<div align="center">

[![aioasr](https://raw.githubusercontent.com/AYMENJD/aioasr/main/docs/pages/assets/brand/readme.svg)](https://aioasr.pages.dev)

[![Version](https://img.shields.io/pypi/v/aioasr?style=flat&logo=pypi&color=ff5c7a)](https://pypi.org/project/aioasr)
[![Python](https://img.shields.io/pypi/pyversions/aioasr?style=flat&color=ff5c7a)](https://pypi.org/project/aioasr)
[![Downloads](https://img.shields.io/pepy/dt/aioasr?style=flat&color=ff5c7a)](https://pypi.org/project/aioasr)
[![Docs](https://img.shields.io/badge/Documentation-21101a?style=flat)](https://aioasr.pages.dev)

</div>

aioasr turns speech into text in async **Python**. It runs on your own machine, on Linux, macOS and Windows, without a GPU or an API key. The engine and the speech models are from [tinyasr](https://github.com/dkaraush/tinyasr).

```python
import asyncio

import aioasr as asr


async def main():
    print(await asr.text("talk.wav", language="en"))


asyncio.run(main())
```

## Features

- **Fast**: One laptop core writes down a minute of speech in about a second
- **Small**: A Python process with a loaded model takes about 110 MB, so it fits on a cheap server
- **Private**: The audio never leaves your machine, and after the first download it works offline
- **Live**: Show text while someone is still speaking, corrected as more is heard
- **73 languages**: Name one, or let it be detected
- **Timed**: Every word has its time, and `to_srt()` and `to_vtt()` write subtitles
- **Command line**: `aioasr talk.mp4 -l en -o talk.srt` works without writing Python
- **Asynchronous**: Your event loop stays free, and one model serves many recordings at once
- **Well-typed**: Complete type information, so your editor can help you
- **Runs on old processors**: Has its own code for AVX2, AVX, SSSE3 and ARM, and picks it when it loads

## Requirements

- Python 3.10+
- A WAV file or raw samples. [MP3, M4A and video](https://aioasr.pages.dev/guides/files/#mp3-m4a-ogg-and-video) work with ffmpeg.

## Installation

```bash
pip install aioasr
```

## Models

Name a language, and its model is downloaded the first time from [Hugging Face](https://huggingface.co/TelegramMessenger/TinyASR), between 30 and 40 MB. It is kept here:

| System  | Folder                        |
| ------- | ----------------------------- |
| Linux   | `~/.cache/aioasr`             |
| macOS   | `~/Library/Caches/aioasr`     |
| Windows | `%LOCALAPPDATA%\aioasr\Cache` |

[Models](https://aioasr.pages.dev/guides/models/) shows how to choose one, change the folder or work offline.

## Examples

Many recordings with one model:

```python
async with asr.open(language="en", workers=4) as speech:
    texts = await asyncio.gather(*(speech.text(path) for path in paths))
```

Live text from any async source of samples:

```python
async with asr.open(language="en") as speech:
    async for event in speech.stream(microphone(), format=asr.PCMFormat(16_000)):
        print(event.kind, event.text)
```

Subtitles:

```python
talk = await asr.recognize("talk.wav", language="en")
Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")
```

Read the [quickstart](https://aioasr.pages.dev/getting-started/quickstart/) and the [guides](https://aioasr.pages.dev/guides/) for more.

## Command line

```bash
aioasr talk.wav -l en               # Print the text
aioasr talk.mp4 -l en -o talk.srt   # Write subtitles
aioasr *.mp3 -l en -o texts/ -w 4   # Many files, four at once
```

Everything but WAV needs [ffmpeg](https://ffmpeg.org/download.html). [Command line](https://aioasr.pages.dev/guides/command-line/) lists all options.

## Speed

| Setup                           | Speed |
| ------------------------------- | ----- |
| All cores, 8 recordings at once | 206x  |
| Default settings, 4 threads     | 115x  |
| One core, AVX2 and VNNI         | 66x   |
| One core, without AVX2          | 32x   |
| One core, without AVX           | 24x   |

Measured on a laptop with an Intel Core i5-12450H. `10x` means that ten minutes of speech take one minute. Measure yours:

```bash
aioasr bench speech.wav --language en
```

[Performance](https://aioasr.pages.dev/guides/performance/) explains the numbers.

## Thanks to

- You for viewing or using this project.

- [@dkaraush](https://github.com/dkaraush) for [tinyasr](https://github.com/dkaraush/tinyasr), the engine inside aioasr, and [its speech models](https://huggingface.co/TelegramMessenger/TinyASR).

## License

GPL-3.0-or-later [License](https://github.com/AYMENJD/aioasr/blob/main/LICENSE)

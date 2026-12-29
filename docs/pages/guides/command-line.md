---
description: Turn recordings and videos into text or subtitles from the terminal with the aioasr command, without writing Python.
---

# Command line

The package comes with a command:

```bash
aioasr talk.wav --language en
```

It prints the text. If your system does not find `aioasr`, write `python -m aioasr` in its place.

MP3, OGG, M4A, FLAC and videos work like WAV, see [Files](files.md). For a rare format such as WMA or AMR, the command uses [ffmpeg](https://ffmpeg.org/download.html) if you have it.

## Subtitles and other formats

The ending of the output picks the format:

```bash
aioasr talk.mp4 -l en -o talk.srt
```

| Format | What you get |
| --- | --- |
| `txt` | The text, the default |
| `srt` | [Subtitles](subtitles.md) for video players and editors |
| `vtt` | Subtitles for a web page |
| `json` | The text, the pieces of speech and the time of every word |

`--format` picks it without a file, for example to pass it on to another program:

```bash
aioasr talk.wav -l en -f json | jq -r '.segments[] | "\(.start) \(.text)"'
```

## Many files

```bash
aioasr *.mp3 -l en -o texts/ -w 4
```

The folder gets one text for each recording, with the same name. `-w 4` decodes four at once, which is faster on a processor with several cores. Without `-o` every text is printed behind the name of its file.

If a file cannot be read, the others are still written. The exit code is then 1.

## Models

A model is downloaded the first time you use its language, and [kept on your disk](models.md). You can also do it before:

```bash
aioasr download en ar
```

`aioasr models` lists all models with their languages, and the folder they are in.

## All options

| Option | What it does |
| --- | --- |
| `-l`, `--language` | The language, such as `en` or `English`. Without it, it is [detected](languages.md) for each file |
| `-f`, `--format` | `txt`, `srt`, `vtt` or `json` |
| `-o`, `--output` | A file, or a folder for several files. Existing texts are replaced |
| `--hotword` | [A name or phrase to expect](better-text.md). Repeat it for more |
| `-w`, `--workers` | Files to decode at once |
| `--threads` | Threads for each file. The default uses up to 4 cores, shared between the workers |
| `--model` | The ID of a model, if a language has more than one |
| `--cache` | Another folder for the models |
| `--offline` | Never download anything |

| Command | What it does |
| --- | --- |
| `aioasr languages` | List the languages and their codes |
| `aioasr models` | List the models |
| `aioasr download` | Download models. `--detect` adds the one that detects languages |
| `aioasr bench` | [Measure your machine](performance.md#measure-your-machine) |

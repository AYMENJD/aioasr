---
description: Which speech model aioasr uses, where it is downloaded from, where it is kept, and how to work without a network.
---

# Models

You name a language, and aioasr does the rest:

1. It picks the model for that language. `en` uses `en-es-it-pt`.
2. If the model is not on your disk, it is downloaded from [Hugging Face](https://huggingface.co/TelegramMessenger/TinyASR), between 30 and 40 MB.
3. The file is checked and kept in your cache folder. From then on, no network is used.

The package itself has no models inside. They are made by the [tinyasr](https://github.com/dkaraush/tinyasr) project.

## Where they are kept

| System | Folder |
| --- | --- |
| Linux | `~/.cache/aioasr`, or `$XDG_CACHE_HOME/aioasr` |
| macOS | `~/Library/Caches/aioasr` |
| Windows | `%LOCALAPPDATA%\aioasr\Cache` |

You can delete the folder at any time. To use another one:

```python
cache = asr.ModelCache("models")

async with asr.open(language="en", cache=cache) as speech:
    ...
```

## See the download

The first run says what it is waiting for and when it has it, on stderr:

```text
Downloading en-es-it-pt (32.2 MB) to /home/me/.cache/aioasr, only this once
Downloaded en-es-it-pt in 4.6 s
```

Each model has its own two lines. Inside `async with asr.open(language="en")`, the model is downloaded and loaded.

In the terminal, `aioasr` also shows how far it is. In your own program, `on_progress` tells you:

```python
def show(model: str, done: int, total: int) -> None:
    print(f"{model}: {done / total:.0%}")


cache = asr.ModelCache(on_progress=show)
speech = asr.open(language="en", cache=cache)
```

If the connection breaks, aioasr tries again a few times and continues where it stopped. So does the next run.

The messages come from the logger `aioasr`. This hides them:

```python
logging.getLogger("aioasr").setLevel(logging.ERROR)
```

## What is downloaded

| Model | Size | When |
| --- | --- | --- |
| Speech, such as `en-es-it-pt` | 30 to 40 MB | The first time you use one of its languages |
| `silero_vad`, which finds where someone speaks | 2 MB | With the first speech model |
| `tinylid`, which detects the language | 4 MB | When you call `text()` or `recognize()` without `language`, or `download_lid()` |
| `tinypar`, which makes paragraphs | 0.7 MB | Only with `paragraphs=True` |

## Choose a model

[Languages](languages.md) lists the model of every language. You need to choose only if a language is in two of them. `fa` is in `en-fa`, which also knows English, and in `fa`, which knows only Persian. By default you get the first one, and the ID picks the other:

```python
async with asr.open("fa", language="fa") as speech:
    ...
```

All IDs:

```python
for model in asr.ModelCache().list():
    print(model.id, model.languages, model.download_bytes)
```

## Work offline

Download on a machine with a network:

```bash
aioasr download en --cache models
aioasr download --detect --cache models  # Only to detect languages
```

Or in Python:

```python
cache = asr.ModelCache("models")
await cache.download("en-es-it-pt")
await cache.download_lid()  # Only to detect languages
```

Copy the folder `models` to the other machine and use it there:

```python
cache = asr.ModelCache("models")

async with asr.open(language="en", cache=cache, download=False) as speech:
    ...
```

With `download=False` nothing is ever downloaded. A missing model raises [`ModelNotCachedError`](../reference/errors.md#modelnotcachederror). The folder can be read-only.

## Your own files

Pass the paths, and there is no cache and no network:

```python
files = asr.ModelFiles("models/en-es-it-pt.tzf", "models/silero_vad.onnx")

async with asr.open(files, language="en") as speech:
    ...
```

The files on Hugging Face end in `.gz`. You can use them like that, but unpacked files load faster.

## Is the download safe?

Every version of aioasr knows the SHA-256 of its models. A file that does not match is thrown away and never loaded.

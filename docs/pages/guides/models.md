---
description: Which speech model aioasr uses, where it is downloaded from, where it is kept, how it is updated, and how to work without a network.
---

# Models

You name a language, and aioasr does the rest:

1. It picks the model for that language. `en` uses `en-ru-uk`.
2. If the model is not on your disk, it is downloaded from [Hugging Face](https://huggingface.co/TelegramMessenger/TinyASR), between 30 and 40 MB.
3. The file is checked and kept in your cache folder. The next start needs no network.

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
Downloading en-ru-uk (33.4 MB) to /home/me/.cache/aioasr, only this once
Downloaded en-ru-uk in 4.6 s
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
| Speech, such as `en-ru-uk` | 30 to 40 MB | The first time you use one of its languages |
| `silero_vad`, which finds where someone speaks | 2 MB | With the first speech model |
| `tinylid`, which detects the language | 4 MB | When you call `text()` or `recognize()` without `language`, or `download_lid()` |
| `tinypar`, which makes paragraphs | 0.7 MB | Only with `paragraphs=True` |

## Updates

The tinyasr project keeps a [list](https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models.json) of the best model for every language. aioasr reads it about once a day, so you get new models and new languages without a new version of aioasr.

This happens in the background, after a model is opened by its language. You never wait for it:

1. The model on your disk is used at once.
2. If the list names another one, that one is downloaded meanwhile.
3. The next time you open the language, the new model is used.

A download that is cut off, because the program ended, continues the next time. Without a network, everything goes on with the models you have. Models that need a newer version of aioasr are left out. Old models stay in the folder.

A new model can write the same recording a little differently. To keep one model, [name it](#choose-a-model) or use `download=False`. Neither looks for updates.

To read the list now:

```python
cache = asr.ModelCache()
await cache.refresh()
```

## Choose a model

[Languages](languages.md) lists the model of every language. Some languages are in more than one: English is in `en-ru-uk`, and also in `en-es-it-pt`. With an ID you get exactly that model, and it is never replaced:

```python
async with asr.open("en-es-it-pt", language="en") as speech:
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
await cache.download("en-ru-uk")
await cache.download_lid()  # Only to detect languages
```

Copy the folder `models` to the other machine and use it there:

```python
cache = asr.ModelCache("models")

async with asr.open(language="en", cache=cache, download=False) as speech:
    ...
```

With `download=False` no network is ever used. A missing model raises [`ModelNotCachedError`](../reference/errors.md#modelnotcachederror). The folder can be read-only.

## Your own files

Pass the paths, and there is no cache and no network:

```python
files = asr.ModelFiles("models/en-ru-uk.tzf", "models/silero_vad.onnx")

async with asr.open(files, language="en") as speech:
    ...
```

The files on Hugging Face end in `.gz`. You can use them like that, but unpacked files load faster.

## Is the download safe?

Every file is checked against its SHA-256. One that does not match is thrown away and never loaded.

aioasr brings the SHA-256 of the models that were there when it was released. For newer ones it comes from Hugging Face, over HTTPS, and only files from the repository of the tinyasr project are accepted. If you want only files that you have chosen in advance, prepare the folder and use `download=False`.

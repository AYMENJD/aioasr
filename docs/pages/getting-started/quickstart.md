---
description: Turn a WAV file into text with a few lines of async Python, then get word times, subtitles and live text.
---

# Quickstart

You need a WAV file with someone speaking. If yours is an MP3, an M4A or a video, see [Files](../guides/files.md) first.

## Get the text

```python
import asyncio

import aioasr as asr


async def main():
    print(await asr.text("talk.wav", language="en"))


asyncio.run(main())
```

The first run downloads the English model, about 32 MB, and [keeps it on your disk](../guides/models.md). After that the program works without a network.

`language` is a code such as `en`, `ar` or `ja`. [Languages](../guides/languages.md) lists all {{ languages }}. If you leave it out, the language is detected first, with one more small model.

!!! tip "Without Python"
    `aioasr talk.wav --language en` does the same in the terminal. [Command line](../guides/command-line.md) has the rest.

## Get more than the text

`recognize()` also returns the time of every word:

```python
talk = await asr.recognize("talk.wav", language="en")

print(talk.text)
print(talk.duration)

for word in talk.words:
    print(word.start, word.end, word.text)
```

The same result can become [subtitles](../guides/subtitles.md):

```python
Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")
```

## Keep the model loaded

`text()` and `recognize()` load the model for one recording and release it. If you have more than one, open the model once:

```python
async with asr.open(language="en") as speech:
    for path in ("monday.wav", "tuesday.wav"):
        print(await speech.text(path))
```

`speech` is a [`Recognizer`](../reference/recognizer.md). Many tasks can share it.

## Listen live

Give `stream()` the samples as they come, and it gives you the text while the person is still talking:

```python
async with asr.open(language="en") as speech:
    async for event in speech.stream(microphone(), format=asr.PCMFormat(16_000)):
        print(event.kind, event.text)
```

[Live audio](../guides/live.md) has a complete program for the microphone.

## Next

- [How it works](how-it-works.md) explains what happens between the sound and the text.
- [Guides](../guides/index.md) are sorted by what you want to build.
- [API reference](../reference/index.md) lists every function and option.

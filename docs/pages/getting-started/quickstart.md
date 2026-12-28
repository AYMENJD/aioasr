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
    async with asr.open(language="en") as speech:
        print(await speech.text("talk.wav"))


asyncio.run(main())
```

`open()` loads the model, and `speech` is a [`Recognizer`](../reference/recognizer.md) that you can use for as many recordings as you like, also from many tasks at once. The model is released at the end of the block.

The first run downloads the English model, about 32 MB, and [keeps it on your disk](../guides/models.md). After that the program works without a network.

`language` is a code such as `en`, `ar` or `ja`. [Languages](../guides/languages.md) lists all {{ languages }}, and shows how to [detect](../guides/languages.md#detect-the-language) the one that is spoken.

!!! tip "Without Python"
    `aioasr talk.wav --language en` does the same in the terminal. [Command line](../guides/command-line.md) has the rest.

## Get more than the text

`recognize()` also returns the time of every word:

```python
talk = await speech.recognize("talk.wav")

print(talk.text)
print(talk.duration)

for word in talk.words:
    print(word.start, word.end, word.text)
```

The same result can become [subtitles](../guides/subtitles.md):

```python
Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")
```

## Load the model once

Loading takes about {{ load }} ms and the memory of a whole model. A bot or a server opens the model once and keeps it. You do not need a block for that:

```python
speech = asr.open(language="en")  # At the top of your file


async def on_voice(path):
    return await speech.text(path)
```

The model loads with the first recording and stays loaded until the program ends. There are two more ways to [open it](../reference/recognition.md#open):

- `speech = await asr.open(language="en")` loads it now, so the first recording does not wait.
- `async with asr.open(language="en") as speech:` loads it now and releases it at the end of the block.

Without a block, `await speech.aclose()` releases the model earlier.

If a script has only one recording, there is a shortcut. It also works without `language`, and then detects it first:

```python
text = await asr.text("talk.wav", language="en")
talk = await asr.recognize("talk.wav", language="en")
```

!!! warning "Not in a loop or a handler"
    `asr.text()` and `asr.recognize()` load the model on every call. For a voice message of three seconds that takes four times as long as with a loaded model, and each call that runs at the same time needs memory for its own copy.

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

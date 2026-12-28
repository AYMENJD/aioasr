---
description: Short answers to common tasks with aioasr, such as voice messages in Telegram, searching a recording, and use without async.
---

# Recipes

Recipes that use `decode()` take it from [Files](files.md#mp3-m4a-ogg-and-video).

## Answer voice messages in Telegram

With [Pytdbot](https://pytdbot.pages.dev), the model is opened once and shared by all chats:

```python
import asyncio

import aioasr as asr
from pytdbot import Client, types

client = Client(
    token="TOKEN",
    api_id=0,
    api_hash="API_HASH",
    files_directory="bot",
    database_encryption_key="KEY",
)


@client.on_message()
async def write_down(client: Client, message: types.Message):
    if not isinstance(message.content, types.MessageVoiceNote):
        return
    file = await message.download()
    if not file:
        return
    text = await speech.text(await decode(file.path))
    await message.reply_text(text or "I could not hear anyone.")


async def main():
    global speech
    async with asr.open(language="en", workers=2) as speech:
        await client.run()


asyncio.run(main())
```

## Find when a word was said

```python
talk = await asr.recognize("talk.wav", language="en")

for word in talk.words:
    if word.text.strip(".,?!").lower() == "budget":
        print(f"{word.start:.1f} s")
```

## Show the progress

```python
import wave

with wave.open("lecture.wav") as file:
    length = file.getnframes() / file.getframerate()

async for piece in speech.segments("lecture.wav"):
    print(f"{piece.end / length:.0%}")
```

## Each speaker on their own channel

```python
import array
import wave

with wave.open("call.wav") as file:  # 16-bit stereo
    layout = asr.PCMFormat(file.getframerate())
    samples = array.array("h", file.readframes(file.getnframes()))

agent, customer = await asyncio.gather(
    speech.recognize(asr.PCM(samples[0::2].tobytes(), format=layout)),
    speech.recognize(asr.PCM(samples[1::2].tobytes(), format=layout)),
)

lines = [(part.start, "Agent", part.text) for part in agent.segments]
lines += [(part.start, "Customer", part.text) for part in customer.segments]
for start, name, text in sorted(lines):
    print(f"{start:6.1f}  {name}: {text}")
```

## Use it without async

In a script or a notebook cell that is not async, `asyncio.run` is enough:

```python
text = asyncio.run(asr.text("talk.wav", language="en"))
```

Jupyter already runs an event loop. There you write `await asr.text(...)` directly in a cell.

## Load at the start, close at the end

Frameworks with a start and a stop function cannot use `async with`. Load and close it yourself:

```python
class Service:
    async def start(self):
        self.speech = await asr.Recognizer.load(language="en", workers=2)

    async def stop(self):
        await self.speech.aclose()
```

---
description: Show text while someone speaks, from the microphone or any other source of samples, and handle partial and final text.
---

# Live audio

This program writes what you say into the terminal. It uses [sounddevice](https://python-sounddevice.readthedocs.io) for the microphone:

```bash
pip install sounddevice
```

```python
import asyncio

import aioasr as asr
import sounddevice

FORMAT = asr.PCMFormat(16_000)


async def microphone():
    loop = asyncio.get_running_loop()
    chunks = asyncio.Queue()

    def heard(data, frames, time, status):
        loop.call_soon_threadsafe(chunks.put_nowait, bytes(data))

    with sounddevice.RawInputStream(
        samplerate=FORMAT.sample_rate,
        channels=1,
        dtype="int16",
        blocksize=1600,
        callback=heard,
    ):
        # The model is ready and the microphone is on
        print("Listening, press Ctrl+C to stop")
        while True:
            yield await chunks.get()


async def main():
    async with asr.open(language="en") as speech:
        async for event in speech.stream(microphone(), format=FORMAT):
            if event.kind == "partial":
                print("\r\033[K" + event.text, end="", flush=True)
            elif event.kind == "final":
                print("\r\033[K" + event.text)


asyncio.run(main())
```

Stop it with Ctrl+C.

## Events

| `event.kind` | Meaning | What to do with `event.text` |
| --- | --- | --- |
| `partial` | What the person is saying right now | Show it in place of the last partial text |
| `final` | A finished piece, after a pause | Put it in place of the partial text and keep it |
| `replace` | The whole text again, in paragraphs | Show it in place of everything |
| `turn_score` | How likely the person is done | Has no text, but `score` and `at` |

`replace` comes once at the end, and only if you [added the paragraph model](languages.md#paragraphs). `turn_score` comes only with `LiveOptions(turn_scores=True)`.

Partial text changes. "Hear the word" becomes "hear the roar" when the rest of the word arrives. Do not act on it, wait for `final`.

## Send the samples yourself

`stream()` reads from an async iterator. If the audio comes to you in a callback or a message handler, open a session and send it:

```python
async with speech.session(format=FORMAT) as session:
    async for chunk in connection:
        for event in await session.send(chunk):
            show(event)
    for event in await session.finish():
        show(event)
```

`finish()` tells the engine that no more audio comes. Without it the last words are lost.

If your framework calls one function for each event, keep the session and leave out the block:

```python
class Call:
    def on_open(self):
        self.session = speech.session(format=FORMAT)

    async def on_audio(self, chunk):
        for event in await self.session.send(chunk):
            show(event)

    async def on_close(self):
        for event in await self.session.finish():
            show(event)
```

It starts with the first `send()` and ends with `finish()`. To stop without the last words, call `aclose()`.

Chunks can have any length. 100 ms is a good size: smaller ones cost more work, larger ones delay the text.

## Several speakers

The workers serve all streams and sessions in turns. A live speaker needs about {{ live_cpu }}% of one core on a [recent laptop](performance.md), so one worker for every three speakers is a good start:

```python
async with asr.open(language="en", workers=2, threads=1) as speech:
    ...
```

If the machine is too slow, `send()` takes longer than the audio it gets, and the text falls behind. This option updates the preview less often:

```python
speech.stream(source, format=FORMAT, options=asr.LiveOptions(low_cpu=True))
```

## Stop early

Leaving a loop with `break` does not tell the stream that you are done. Use `async with` when you may do that:

```python
async with speech.stream(microphone(), format=FORMAT) as events:
    async for event in events:
        if event.kind == "final" and "stop" in event.text.lower():
            break
```

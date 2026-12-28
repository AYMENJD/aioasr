---
description: Decode many recordings at once with workers, keep a queue under control, and cancel what is no longer needed.
---

# Many recordings

A recognizer decodes one recording at a time unless you give it more workers:

```python
async with asr.open(language="en", workers=4) as speech:
    texts = await asyncio.gather(*(speech.text(path) for path in paths))
```

You can start as many tasks as you like. Those that do not get a worker wait for their turn, and the event loop stays free.

## Workers and threads

There are two ways to use more cores:

| Option | What it does | Good for |
| --- | --- | --- |
| `workers` | Decodes more recordings at the same time | Many recordings, many live speakers |
| `threads` | Makes each recording faster | One recording that someone waits for |

Without `threads`, each worker gets its share of the cores, up to 4. That is right for most programs.

For the most work per second, use one worker for each core. Two threads never finish two recordings faster than two workers do.

```python
import os

speech = asr.open(language="en", workers=os.cpu_count(), threads=1)
```

Workers share the model, so each one adds only a small amount of memory. [Performance](performance.md#memory) has numbers.

## A folder

```python
import asyncio
from pathlib import Path

import aioasr as asr


async def write(speech: asr.Recognizer, path: Path) -> None:
    try:
        text = await speech.text(path)
    except asr.AudioError as error:
        print(path.name, "skipped:", error)
        return
    path.with_suffix(".txt").write_text(text, encoding="utf-8")


async def main():
    async with asr.open(language="en", workers=4) as speech:
        paths = Path("calls").glob("*.wav")
        await asyncio.gather(*(write(speech, path) for path in paths))


asyncio.run(main())
```

## Cancel

Cancel the task, and its recording stops:

```python
try:
    text = await asyncio.wait_for(speech.text("long.wav"), timeout=30)
except asyncio.TimeoutError:
    text = ""
```

A step that already runs is finished first, which takes a fraction of a second. The worker is then free for the next recording.

## Limits

One recognizer holds at most 128 recordings and live sessions open at the same time. More tasks than that wait. `max_pending` limits how many pieces of audio may wait for the workers, so a fast producer cannot fill the memory.

## Files and live audio together

A worker that decodes a file works on it in short steps, and live sessions on the same worker wait for these steps. If the delay of live text matters, open one recognizer for live audio and another for files.

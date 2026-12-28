---
description: Run aioasr on a cheap server or a single-board computer, with one core and little memory, and in Docker.
---

# Small servers

aioasr is made for machines without a GPU, and it does not need a strong processor either. A server with one core and 512 MB of memory is enough for recordings and a live speaker or two.

## One core

```python
async with asr.open(language="en") as speech:
    ...
```

The defaults already fit: one worker, and one thread if there is one core. More workers do not make one core faster. They only divide it.

Measured on one core of a laptop, limited to what older processors can do:

{{ small_table }}

A cheap server is slower than this laptop, because its cores run at a lower speed and are shared with others. [Measure yours](performance.md#measure-your-machine) before you plan with a number.

## Little memory

| State | Memory of the whole Python process |
| --- | --- |
| Model loaded, one recording | {{ memory }} MB |
| {{ parallel_workers }} recordings at once | {{ parallel_memory }} MB |

The length of a recording does not matter if you pass a path. With `PCM` the samples are in memory too, about 2 MB for each minute at 16 kHz.

If memory is short:

- Open one recognizer and share it. Every `open()` loads a model.
- Use fewer workers.
- Do not start one process for each request. Web servers with several processes load the model in each of them.

Closing a recognizer gives its memory back to the system. A program can open one, work through a queue, close it and stay small until the next time.

## Raspberry Pi and other ARM boards

There is a wheel for 64-bit ARM, with its own fast code for processors with dot product instructions, such as the one of the Raspberry Pi 5. The Raspberry Pi 4 does not have them and uses the general ARM code. Install a 64-bit system, because there is no wheel for 32-bit.

## Docker

```dockerfile
FROM python:3.13-slim
RUN {{ install }}

# Put the model into the image, so a new container starts at once
RUN python -c "import asyncio, aioasr as asr; \
    asyncio.run(asr.ModelCache().download('en-es-it-pt'))"

COPY app.py .
CMD ["python", "app.py"]
```

If the container has a CPU limit such as `--cpus 1`, the default for `threads` respects it.

## Leave room for others

On a server that also does other work, limit the engine to a part of the cores:

```python
asr.open(language="en", workers=1, threads=1)
```

Or give the whole program a lower priority, so it only uses what is left:

```bash
nice -n 10 python app.py
```

---
description: Recognize WAV files, convert MP3, M4A, OGG and video with ffmpeg, pass sound from memory, and get text piece by piece.
---

# Files

```python
async with asr.open(language="en") as speech:
    talk = await speech.recognize("talk.wav")
```

WAV files can have any sample rate from 8 to 192 kHz, any number of channels up to 32, and 8, 16, 24 or 32-bit samples. Channels are mixed into one.

## MP3, M4A, OGG and video

aioasr reads WAV and raw samples. For everything else, let [ffmpeg](https://ffmpeg.org/download.html) decode the sound and pass it on without a file in between:

```python
import asyncio

import aioasr as asr

FORMAT = asr.PCMFormat(16_000)


async def decode(path: str) -> asr.PCM:
    output = f"-vn -ac 1 -ar {FORMAT.sample_rate} -f s16le -"
    command = f"ffmpeg -nostdin -v error -i INPUT {output}"
    process = await asyncio.create_subprocess_exec(
        *(path if part == "INPUT" else part for part in command.split()),
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    samples, problem = await process.communicate()
    if process.returncode:
        raise ValueError(problem.decode(errors="replace"))
    return asr.PCM(samples, format=FORMAT)


async def main():
    async with asr.open(language="en") as speech:
        print(await speech.text(await decode("talk.mp3")))


asyncio.run(main())
```

An hour takes about 115 MB in memory this way. For very long recordings, let ffmpeg write a WAV file and pass its path. Files are read piece by piece.

!!! note "A path that comes from other people"
    The path is passed as one argument and never goes through a shell. ffmpeg also opens URLs, so check that the file exists before you pass a name that someone else chose.

## Sound in memory

[`PCM`](../reference/audio.md#pcm) is a block of samples with its format:

```python
sound = asr.PCM(samples, format=asr.PCMFormat(44_100, channels=2))
talk = await speech.recognize(sound)
```

`samples` is `bytes`, `bytearray` or `memoryview`. A NumPy array works through its bytes:

```python
layout = asr.PCMFormat(16_000, encoding="f32le")
sound = asr.PCM(array.astype("<f4").tobytes(), format=layout)
```

| Encoding | Samples |
| --- | --- |
| `s16le` | 16-bit integers, the default |
| `f32le` | 32-bit floats between -1 and 1 |

## Text piece by piece

A long recording does not have to finish before you see its text. `segments()` gives each piece as soon as it is ready:

```python
async with asr.open(language="en") as speech:
    async with speech.segments("lecture.wav") as pieces:
        async for piece in pieces:
            print(f"{piece.start:.1f}", piece.text)
```

The inner `async with` releases the decoder at once if you leave the loop early. If you always read to the end, you can loop over `speech.segments(...)` directly.

## Words

[`Word`](../reference/results.md#word) has the text, `start` and `end` in seconds, and `join`. Languages such as Japanese and Chinese do not put spaces between words. There a word is one or a few characters, and `join` is true. Use `.text` of the result or segment to put words together correctly.

## Nobody speaks

A recording without speech is not an error. `text` is empty and `segments` is an empty tuple.

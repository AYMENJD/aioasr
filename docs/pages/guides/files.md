---
description: Recognize MP3, OGG, M4A, FLAC, WAV and video files without ffmpeg, pass sound from memory, and get text piece by piece.
---

# Files

```python
async with asr.open(language="en") as speech:
    talk = await speech.recognize("talk.mp3")
```

This works the same way for a voice message, a song, a phone call or a film:

| File | Sound inside |
| --- | --- |
| `.ogg`, `.oga`, `.opus` | Opus, Vorbis, FLAC |
| `.mp3`, `.mp2` | MP3, MP2 |
| `.m4a`, `.mp4` | AAC, ALAC, Opus, MP3 |
| `.mov` | AAC, plain samples |
| `.webm`, `.mkv`, `.mka` | Opus, Vorbis, AAC, MP3, FLAC |
| `.flac` | FLAC |
| `.wav`, `.aiff` | 8 to 32-bit samples, floats, A-law, µ-law, ADPCM |
| `.caf` | Plain samples, ALAC, Opus |
| `.aac` | AAC |

You do not need ffmpeg for any of them. The content decides, so a wrong ending does no harm. Any sample rate from 8 to 192 kHz is fine, and all channels are mixed into one.

A file is read piece by piece, so a film needs no more memory than a voice message. If a recording was cut off, you get the text up to that point.

## Other formats

WMA, AMR, AC-3, AVI and AAC with more than two channels are not built in. For them, let [ffmpeg](https://ffmpeg.org/download.html) decode the sound and pass it on without a file in between:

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
        print(await speech.text(await decode("talk.amr")))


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

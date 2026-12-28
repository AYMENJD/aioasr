---
description: Write SRT and WebVTT subtitles, choose how long lines and cues may be, and add them to a video.
---

# Subtitles

```python
from pathlib import Path

async with asr.open(language="en") as speech:
    talk = await speech.recognize("talk.wav")

Path("talk.srt").write_text(talk.to_srt(), encoding="utf-8")
Path("talk.vtt").write_text(talk.to_vtt(), encoding="utf-8")
```

| Format | For |
| --- | --- |
| `to_srt()` | Video players, YouTube and most editors |
| `to_vtt()` | The `<track>` element of a web page |

```text
1
00:00:00,560 --> 00:00:05,200
Under certain conditions, you may hear the
roar of the water rushing from the rock

2
00:00:05,440 --> 00:00:08,040
at a distance of half
a mile, or even more,
```

In the terminal, `aioasr talk.mp4 -l en -o talk.srt` does it in [one command](command-line.md).

## Length

Long speech is divided where a sentence ends, at a pause or behind a comma. The two lines of a cue get a similar length. Three options set the limits:

```python
talk.to_srt(width=32, lines=1, seconds=4)
```

| Option | Default | Limit |
| --- | --- | --- |
| `width` | `42` | Characters in a line |
| `lines` | `2` | Lines in a cue |
| `seconds` | `7` | Time a cue stays on the screen |

Characters of Chinese, Japanese and Korean are wide. `width=16` to `20` fits them better.

## From a video and back

Pass the video itself, its sound is read directly:

```python
talk = await speech.recognize("talk.mp4")
```

[ffmpeg](https://ffmpeg.org/download.html) adds the subtitles as a track that people can turn on:

```bash
ffmpeg -i talk.mp4 -i talk.srt -c copy -c:s mov_text \
    -metadata:s:s:0 language=eng subtitled.mp4
```

## Your own format

Everything is in the words. This writes lyrics, one line for each piece of speech:

```python
for piece in talk.segments:
    minutes, seconds = divmod(piece.start, 60)
    print(f"[{minutes:02.0f}:{seconds:05.2f}]{piece.text}")
```

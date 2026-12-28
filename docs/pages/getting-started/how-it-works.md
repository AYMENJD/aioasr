---
description: What aioasr does between the sound and the text, where the work runs, and what stays in memory.
---

# How it works

## From sound to text

1. **Samples.** The file is decoded piece by piece, mixed into one channel and resampled to 16 kHz.
2. **Speech.** A small model finds where someone speaks. Silence is skipped, so it costs almost nothing.
3. **Words.** The speech model reads the spoken parts and writes tokens with their times.
4. **Text.** Several guesses are kept until a pause, then the best one is chosen, with punctuation and capital letters.

A recording is cut at pauses. Each piece between two pauses becomes a [`Segment`](../reference/results.md#segment).

## Live and file recognition are different

A file is known from beginning to end, so the model always looks ahead before it decides. That gives the best text.

With live audio you want to see something at once. The engine writes a quick preview first and corrects it as more sound arrives. When the person pauses, the piece is decoded once more with everything that was heard, and that text stays.

If you have the whole recording, use `recognize()`, even if you want results early. `segments()` gives them piece by piece.

## Where the work runs

The engine is written in Rust and runs on its own threads, outside Python's lock. Your event loop only waits for answers, so a web server or a bot keeps responding while an hour of audio is decoded. [Performance](../guides/performance.md) has the measured delay.

```text
your tasks ──► asyncio ──► queue ──► worker ──► text
                                     worker
                                     one copy of the model
```

Recordings are decoded in short steps, and each step goes to the next free worker. A worker does one step at a time, so the number of workers is the number of recordings that are decoded at once. All workers read the same copy of the model, so ten workers do not need ten times the memory.

## What stays in memory

- The model, once per `open()`.
- The state of each recording that is being decoded. Files are read in small pieces, so an hour needs no more than a minute.
- Nothing after the block ends or after `aclose()`. The memory goes back to the system.

## Built on tinyasr

The speech engine is [tinyasr](https://github.com/dkaraush/tinyasr) by [dkaraush](https://github.com/dkaraush), and the speech models are from the same project. aioasr brings it to async Python: the workers, live streams, model downloads, subtitles and types. It also adds faster code for x86-64 processors, with old ones included.

[Symphonia](https://github.com/pdeljanov/Symphonia) opens the audio and video files. It is under the [Mozilla Public License 2.0](https://github.com/pdeljanov/Symphonia/blob/master/LICENSE). The decoder for Opus is our own, written after the [reference implementation](https://opus-codec.org).

The model that finds speech is [Silero VAD](https://github.com/snakers4/silero-vad). The speech models were trained mainly on [YODAS v3](https://huggingface.co/datasets/espnet/yodas3).

aioasr, tinyasr and its models are under the GPL, version 3 or later. If you give a program with them to others, its source code has to be open too.

## Privacy

The audio never leaves your machine. The only network traffic is the download of a model, from Hugging Face, the first time you need it. Pass `download=False` to rule out even that.

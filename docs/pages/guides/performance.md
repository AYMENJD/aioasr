---
description: Measured speed, memory and delay of aioasr on different processors, how the numbers were made, and how to measure your machine.
---

# Performance

{{ speed_table }}

The speed says how much audio is written down in the time that passes. At {{ speed_one }}x, a minute of speech takes {{ minute }} seconds.

These numbers are from {{ machine }}, with the model `en-es-it-pt` and the default options. The rows without AVX2 or AVX run the engine's code for such processors on the same machine. A real old processor is slower.

The recordings are English audiobooks from LibriSpeech:

| Rows | Recordings |
| --- | --- |
| 8 recordings at once | 229 recordings of up to eight minutes, {{ corpus_minutes }} minutes in total |
| 4 threads, and one core with AVX2 | Three chapters of two to three and a half minutes |
| Without AVX2 and without AVX | One of these chapters. It is a slow one: with AVX2 it ran at 32x, not at {{ speed_one }}x |

Speed depends on the recording, so yours can be faster or slower.

## Compared with tinyasr

aioasr runs on a tuned copy of [tinyasr](https://github.com/dkaraush/tinyasr). The column `tinyasr` is the original engine in a plain Rust program, with the same model, recordings and options. aioasr was measured as you use it, from Python. Both took turns on the same machine, and the middle of three to five runs counts.

- On one core with AVX2, aioasr is 14% faster.
- Without AVX it is almost twice as fast, because it has integer code for such processors.
- With AVX but without AVX2, the difference is only about 3%.
- Both get {{ wer }}% of the words wrong. The text differs in small details.

ARM processors, such as Apple silicon and the Raspberry Pi, are not compared yet. Most of our changes are for Intel and AMD, so expect a smaller difference there.

## Measure your machine

The benchmark is part of the package. It needs a 16-bit WAV file with speech, repeats it to a minute and prints a report:

```bash
aioasr bench speech.wav --language en
```

```text
{{ report }}
```

`--markdown` prints a table and `--json` prints data for a program. `--runs` and `--workers` change how much is measured.

Close other programs before you measure. Laptops run slower on battery and when they are hot, so repeat the test and compare the middle values.

## Reading files

The sound of a file is decoded while it is recognized, on the same worker. This is the processor time to turn a file into the samples that the model needs, on one core:

{{ files }}

aioasr has its own decoder for Opus, the format of voice messages. The model hears nothing above 8 kHz, so the decoder does not compute it. In ten kinds of speech and music it needed less time than libopus, the reference decoder, and than six decoders written in Rust.

A program that only reads files peaks at 12 MB of memory, however long they are.

## Threads

One recording gets faster with more threads, but not in proportion. Four threads are about {{ gain }} times as fast as one. That is why the default stops at 4. If you have several recordings, [use workers](workers.md#workers-and-threads).

```python
asr.open(language="en", threads=8)
```

The text is the same with every number of threads.

## Processors

The engine contains code for several generations of processors and picks the best when it loads. `aioasr.KERNELS` says which:

| Value | Processors |
| --- | --- |
| `avx512-vnni`, `avx-vnni` | Intel and AMD, about 2020 and later |
| `avx2` | Intel since 2013, AMD since 2015 |
| `avx` | Intel since 2011, AMD since 2011 |
| `ssse3` | Intel since 2006, AMD since 2011, and virtual machines that hide AVX |
| `portable` | Any other processor. The text can differ in small details. |
| `neon-i8mm`, `neon-dotprod` | Apple silicon, AWS Graviton 2 and later, Raspberry Pi 5 |
| `neon` | All other 64-bit ARM, such as Raspberry Pi 4 |

From `ssse3` on, all x86 variants give exactly the same text.

A virtual machine sometimes hides what the processor can do. If you see `ssse3` on a modern server, set the processor type of the virtual machine to `host`.

## Memory

A process with a loaded model and one recording peaks at {{ memory }} MB. With {{ parallel_workers }} recordings at once it peaks at {{ parallel_memory }} MB, because the workers share the model. Python itself is part of both numbers.

Long-running programs do not grow. The test suite opens and closes recognizers many times and fails if the memory does not come back.

## Your event loop

While a recording was decoded, the longest delay of the event loop was {{ delay }} ms. Reading files and decoding never happen on the thread of the loop.

## Accuracy

On {{ corpus_minutes }} minutes of English audiobooks from the [LibriSpeech](https://www.openslr.org/12) `dev-clean-2` set, {{ wer }}% of the words were wrong with the default options. The speed work did not change this: the original engine makes the same number of mistakes.

Audiobooks are easy. Meetings, phone calls and noise give more mistakes, and other languages have their own numbers. [Better text](better-text.md) says what you can do.

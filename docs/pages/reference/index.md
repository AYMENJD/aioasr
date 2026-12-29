---
description: Every public name of aioasr on one page, with links to its options.
---

# API reference

Everything is imported from `aioasr`. The guides use a short name for it:

```python
import aioasr as asr
```

## Functions

| Name | What it does |
| --- | --- |
| [`open()`](recognition.md#open) | Load a model for many recordings and live audio |
| [`text()`](recognition.md#text) | Shortcut for a single recording, only the text |
| [`recognize()`](recognition.md#recognize) | Shortcut for a single recording, with word times and subtitles |

## Classes

| Page | Names |
| --- | --- |
| [Recognizer](recognizer.md) | `Recognizer`, `Session`, `Stream` |
| [Results](results.md) | `Result`, `Segment`, `Word`, `LanguageGuess` |
| [Live events](events.md) | `Partial`, `Final`, `Replace`, `TurnScore`, `Event` |
| [Audio and options](audio.md) | `PCM`, `PCMFormat`, `DecodeOptions`, `LiveOptions`, and the types of arguments |
| [Models](models.md) | `ModelCache`, `ModelFiles`, `ModelInfo` |
| [Errors](errors.md) | `ASRError` and its kinds |

The package has type information for editors and type checkers.

## Constants

::: ENGINE_VERSION

::: KERNELS

::: LANGUAGES

---
description: The errors of aioasr, when each one is raised, and how to answer them in a program that keeps running.
---

# Errors

All errors of the library are kinds of [`ASRError`](../reference/errors.md#asrerror):

```python
try:
    text = await speech.text(path)
except asr.AudioError:
    text = "This file cannot be read."
except asr.ASRError as error:
    log.exception("Recognition failed")
```

| Error | Usual cause | What to do |
| --- | --- | --- |
| `AudioError` | The file is no WAV, is missing or damaged, or samples end in the middle of a frame | [Convert it](files.md#mp3-m4a-ogg-and-video) or tell the sender |
| `LanguageError` | The model does not know the language | [Look up the code](languages.md) |
| `LanguageDetectionError` | Speech in an unclear or unknown language | Ask for the language |
| `ModelError` | No network, a full disk, or a damaged model file | Try again later |
| `ModelNotCachedError` | The model is missing and `download=False` | [Download it in advance](models.md#work-offline) |
| `ClosedError` | The recognizer was closed while a call was running | Expected when a program stops |
| `SessionClosedError` | `send()` after `finish()`, or after a cancelled `send()` | Open a new session |

Wrong options, such as `workers=0`, raise `ValueError`.

A failed recording does not harm the others. The recognizer stays open, and the next call works.

## No text is not an error

If nobody speaks, the text is empty. Check for that before you use it:

```python
if not text:
    return "I could not hear anyone."
```

## One loop

A recognizer works in one event loop at a time. You can use it in one `asyncio.run()` after another, but a second loop that runs at the same time in another thread gets `RuntimeError`. Open a recognizer for each of them.

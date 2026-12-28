---
description: Get names and special words right with hotwords, choose the beam and record sound that is easy to understand.
---

# Better text

## Names and special words

A model writes what it has seen before. Tell it which rare words to expect:

```python
options = asr.DecodeOptions(hotwords=("Pytdbot", "Sadiq Khan", "kubectl"))

text = await speech.text("standup.wav", options=options)
```

Keep the list short. The more phrases it has, the more likely one appears where nobody said it.

You can also give whole texts, for example the agenda of the meeting. Likely phrases are taken from them, and the number says how much each text counts:

```python
options = asr.DecodeOptions(context_sources=((agenda, 1.0), (last_notes, 0.5)))
```

A phrase helps when the model is unsure. It does not replace a word that was clearly heard. If your phrases still come out wrong, raise `context_score` in small steps from its default of 1.3. If they appear where nobody said them, lower it.

The same options work for live audio with [`LiveOptions`](../reference/audio.md#liveoptions). They affect the final text, not the preview.

## Beam

While decoding, the engine keeps the four best guesses. This is called the beam, and you can make it wider:

```python
options = asr.DecodeOptions(beam=8)
```

The words that were wrong in 62 minutes of [LibriSpeech](performance.md#accuracy):

| `beam` | Wrong words |
| --- | --- |
| `1` | 4.94% |
| `4`, the default | 4.93% |
| `8` | 4.80% |
| `16` | 4.78% |

The time was nearly the same for all of them, so try `8` if every word counts. A beam of `1` ignores hotwords.

## The sound itself

Nothing helps as much as a clear recording:

- Put the microphone close to the speaker. Echo is worse than quiet noise.
- Do not record below 16 kHz if you can choose. Phone calls at 8 kHz work, with more mistakes.
- Compare before you filter noise. Filters also remove parts of the voice, and the text can get worse.
- If each speaker has a channel, split the channels and recognize them one by one. aioasr mixes them otherwise.

## Measure

Test with your own recordings, not with a clean example. Write down ten of them by hand and count the wrong words before and after a change.

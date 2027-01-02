---
description: All languages of aioasr with their codes and models, how to detect the spoken language, and how to add paragraphs.
---

# Languages

`language` picks the model:

```python
async with asr.open(language="ar") as speech:
    print(await speech.text("clip.wav"))
```

You can write it the way you have it:

| You pass | You get |
| --- | --- |
| `en`, `EN` | English |
| `English` | English |
| `en-US`, `pt_BR`, as phones, browsers and Telegram send them | English, Portuguese |
| `zh-TW` | Chinese in traditional characters |

A typing mistake raises [`LanguageError`](../reference/errors.md#languageerror) with a hint, such as `did you mean 'en' (English)?`.

## Let people choose

`LANGUAGES` has the code and the name of every language, sorted by name. This fills a menu:

```python
for code, name in asr.LANGUAGES.items():
    menu.add(name, value=code)
```

In the terminal, `aioasr languages` prints the same list.

## All languages

aioasr knows {{ languages }} languages with {{ models }} models. Languages that share a model also share its download. [Models](models.md) explains where the files come from and where they are kept.

{{ language_table }}

## Another script

Some languages can be written in more than one way. Add the script to the code:

| Code | Text |
| --- | --- |
| `hi-Deva`, `mr-Deva` | Hindi and Marathi in Devanagari letters |
| `ja-Hira`, `ja-Kana` | Japanese in hiragana or katakana only |
| `ku-Kurmanji`, `ku-Sorani` | The two main forms of Kurdish |
| `no-Bokmål`, `no-Nynorsk` | The two written forms of Norwegian |
| `sr-Latn` | Serbian in Latin letters |
| `uz-Latn`, `uz-Cyrl` | Uzbek in Latin or Cyrillic letters |
| `zh-Hans`, `zh-Hant` | Chinese in simplified or traditional characters |

Arabic has codes for its dialects: `ar-EG`, `ar-Levantine`, `ar-Gulf`, `ar-IQ`, `ar-MA`, `ar-DZ`, `ar-TN`, `ar-LY`, `ar-SD`, `ar-YE` and `ar-MR`. Use `ar` if you do not know which one it is.

## Detect the language

For a single recording, leave `language` out of `asr.recognize()` or `asr.text()`, and it is detected before the text is written:

```python
talk = await asr.recognize("clip.wav")
print(talk.language, talk.text)
```

This downloads one more model of 4 MB. `asr.recognize()` loads the models on every call, so in a bot or a server use `detect_language()` as shown below. If the language is not clear, you get [`LanguageDetectionError`](../reference/errors.md#languagedetectionerror) in place of a wrong text.

If you know which languages are possible, say so. The answer is then faster and more often right:

```python
cache = asr.ModelCache()

async with asr.open("en-ru-uk", lid=await cache.download_lid()) as speech:
    guess = await speech.detect_language("clip.wav", candidates=("ru", "uk"))
    if guess and guess.score > 0.6:
        print(await speech.text("clip.wav", language=guess.language))
```

One recording is written in one language. A person who changes the language in the middle is not followed.

## Paragraphs

Another small model divides long text into paragraphs. It is for live audio, where a `replace` event brings the finished text at the end:

```python
files = await asr.ModelCache().download("en-ru-uk", paragraphs=True)

async with asr.open(files, language="en") as speech:
    ...
```

"""Public audio, decoder, and recognition value types."""

from __future__ import annotations

import math
from dataclasses import dataclass, field
from os import PathLike
from typing import TYPE_CHECKING, Literal, TypeAlias

if TYPE_CHECKING:
    from collections.abc import Iterator

PathInput: TypeAlias = str | PathLike[str]
"""A path as text or as `pathlib.Path`."""

Encoding: TypeAlias = Literal["s16le", "f32le"]
"""How one sample is stored: a 16-bit integer or a 32-bit float, little-endian."""

PCMBytes: TypeAlias = bytes | bytearray | memoryview
"""Raw samples. The channels take turns in it."""


@dataclass(frozen=True, slots=True)
class PCMFormat:
    """How raw samples are laid out.

    Args:
        sample_rate: Samples per second, from 8,000 to 192,000.
        channels: Number of channels, from 1 to 32. They are mixed into one.
        encoding: `s16le` for 16-bit integers or `f32le` for 32-bit floats.
    """

    sample_rate: int
    channels: int = field(default=1, kw_only=True)
    encoding: Encoding = field(default="s16le", kw_only=True)

    def __post_init__(self) -> None:
        if not isinstance(self.sample_rate, int) or not 8_000 <= self.sample_rate <= 192_000:
            raise ValueError("sample_rate must be an integer from 8000 to 192000")
        if not isinstance(self.channels, int) or not 1 <= self.channels <= 32:
            raise ValueError("channels must be an integer from 1 to 32")
        if self.encoding not in ("s16le", "f32le"):
            raise ValueError("encoding must be s16le or f32le")

    @property
    def frame_bytes(self) -> int:
        """Bytes of one frame, which is one sample of every channel."""
        return self.channels * (2 if self.encoding == "s16le" else 4)


@dataclass(frozen=True, slots=True)
class PCM:
    """Sound in memory, with its layout.

    Args:
        data: Whole frames of samples.
        format: How the samples are laid out.
    """

    data: PCMBytes
    format: PCMFormat = field(kw_only=True)


AudioSource: TypeAlias = PathInput | PCM
"""A recording: the path of an audio or video file, or `PCM` in memory."""


@dataclass(frozen=True, slots=True, kw_only=True)
class DecodeOptions:
    """How text is chosen, for files and for live audio.

    Args:
        beam: Guesses that are kept while decoding, from 1 to 64. With 1, hotwords have no effect.
        hotwords: Phrases to expect, such as names. They are spelled as you write them.
        context_sources: Texts to take likely phrases from, each with a weight. Use it
            in place of `hotwords`.
        context_score: How strongly the phrases are preferred. The default is the engine's.
    """

    beam: int = 4
    hotwords: tuple[str, ...] = ()
    context_sources: tuple[tuple[str, float], ...] = ()
    context_score: float | None = None

    def __post_init__(self) -> None:
        if not isinstance(self.beam, int) or not 1 <= self.beam <= 64:
            raise ValueError("beam must be an integer from 1 to 64")
        if self.hotwords and self.context_sources:
            raise ValueError("choose either hotwords or context_sources")
        if self.context_score is not None and (
            not math.isfinite(self.context_score) or self.context_score <= 0
        ):
            raise ValueError("context_score must be positive and finite")
        if any(not math.isfinite(weight) or weight <= 0 for _, weight in self.context_sources):
            raise ValueError("context source weights must be positive and finite")


@dataclass(frozen=True, slots=True, kw_only=True)
class LiveOptions(DecodeOptions):
    """Options for live audio. It takes everything that `DecodeOptions` takes.

    Args:
        low_cpu: Update the preview less often, to use less of the processor.
        turn_scores: Also send `TurnScore` events.
    """

    low_cpu: bool = False
    turn_scores: bool = False


@dataclass(frozen=True, slots=True)
class Word:
    """A word and its time. In some languages it is a character or a syllable.

    Args:
        text: The word, with the punctuation behind it.
        start: Seconds from the start of the audio.
        end: Seconds from the start of the audio.
        join: Whether it follows the word before it without a space.
    """

    text: str
    start: float
    end: float
    join: bool = False


def _render(words: tuple[Word, ...]) -> str:
    return "".join(
        word.text if index == 0 or word.join else " " + word.text
        for index, word in enumerate(words)
    )


@dataclass(frozen=True, slots=True)
class Segment:
    """A finished piece of speech, between two pauses.

    Args:
        words: The words with their times.
    """

    words: tuple[Word, ...]

    @property
    def text(self) -> str:
        """The words as one text."""
        return _render(self.words).strip()

    @property
    def start(self) -> float:
        """Second at which the first word starts."""
        return self.words[0].start if self.words else 0.0

    @property
    def end(self) -> float:
        """Second at which the last word ends."""
        return self.words[-1].end if self.words else 0.0


_SENTENCE_END = (".", "?", "!", "…", "。", "？", "！", "؟", "۔", "।", "։")  # noqa: RUF001
_PAUSE_AFTER = (*_SENTENCE_END, ",", ";", ":", "،", "؛", "、", "，")  # noqa: RUF001


def _units(words: tuple[Word, ...], width: int) -> list[tuple[Word, ...]]:
    """Group the tokens that must stay together: a word with what joins it.

    Languages written without spaces join every token, so there a unit is one token
    and the punctuation behind it.
    """
    units: list[list[Word]] = []
    spaced = sum(not word.join for word in words) * width >= sum(len(w.text) for w in words)
    for word in words:
        text = word.text.strip()
        if not text:
            continue
        joins = word.join and (spaced or not text[0].isalnum())
        if units and joins:
            units[-1].append(word)
        else:
            units.append([word])
    return [tuple(unit) for unit in units]


def _flat(units: list[tuple[Word, ...]]) -> str:
    return " ".join(_render(tuple(word for unit in units for word in unit)).split())


def _split(
    words: tuple[Word, ...], width: int, lines: int, seconds: float
) -> Iterator[list[tuple[Word, ...]]]:
    """Cut a segment into cues that fit on the screen, where a sentence or a phrase ends."""
    room = width * lines
    cue: list[tuple[Word, ...]] = []
    for unit in _units(words, width):
        if cue:
            long = unit[-1].end - cue[0][0].start > seconds
            pause = unit[0].start - cue[-1][-1].end > 1.0
            ended = _flat(cue).endswith(_SENTENCE_END) and len(_flat(cue)) >= width // 2
            if pause or ended:
                yield cue
                cue = []
            elif long or len(_flat([*cue, unit])) > room:
                # Prefer the last comma of the second half over a cut in the middle of a phrase
                at = next(
                    (
                        i
                        for i in range(len(cue), len(cue) // 2, -1)
                        if _flat(cue[:i]).endswith(_PAUSE_AFTER)
                    ),
                    len(cue),
                )
                yield cue[:at]
                cue = cue[at:]
        cue.append(unit)
    if cue:
        yield cue


def _wrap(cue: list[tuple[Word, ...]], width: int) -> str:
    """Break a cue into lines of similar length."""
    text = _flat(cue)
    count = -(-len(text) // width)
    if count < 2:
        return text
    rows = []
    while cue and count > 1:
        goal = len(_flat(cue)) / count
        sizes = [len(_flat(cue[:i])) for i in range(1, len(cue) + 1)]
        fits = [i for i, size in enumerate(sizes) if size <= width] or [0]
        at = min(fits, key=lambda i: abs(sizes[i] - goal)) + 1
        rows.append(_flat(cue[:at]))
        cue, count = cue[at:], count - 1
    return "\n".join([*rows, _flat(cue)] if cue else rows)


def _cue_time(seconds: float, sep: str) -> str:
    whole, millis = divmod(max(0, round(seconds * 1000)), 1000)
    minutes, seconds_ = divmod(whole, 60)
    hours, minutes = divmod(minutes, 60)
    return f"{hours:02d}:{minutes:02d}:{seconds_:02d}{sep}{millis:03d}"


@dataclass(frozen=True, slots=True)
class Result:
    """Everything that was heard in a recording.

    Args:
        language: The language that was decoded. `None` if there was no speech to detect it from.
        duration: Length of the recording in seconds.
        segments: Pieces of speech in order. Empty when nobody speaks.
    """

    language: str | None
    duration: float
    segments: tuple[Segment, ...]

    @property
    def words(self) -> tuple[Word, ...]:
        """All words with their times, in order."""
        return tuple(word for part in self.segments for word in part.words)

    @property
    def text(self) -> str:
        """The whole text."""
        return _render(self.words).strip()

    def to_srt(self, *, width: int = 42, lines: int = 2, seconds: float = 7.0) -> str:
        """Return the text as SubRip subtitles.

        Args:
            width: Longest line, in characters.
            lines: Lines a cue may have.
            seconds: Longest time a cue may stay on the screen.
        """
        cues = [
            f"{index}\n{_cue_time(start, ',')} --> {_cue_time(end, ',')}\n{text}\n"
            for index, (start, end, text) in enumerate(self._cues(width, lines, seconds), 1)
        ]
        return "\n".join(cues)

    def to_vtt(self, *, width: int = 42, lines: int = 2, seconds: float = 7.0) -> str:
        """Return the text as WebVTT subtitles, for the `<track>` element of a web page.

        Args:
            width: Longest line, in characters.
            lines: Lines a cue may have.
            seconds: Longest time a cue may stay on the screen.
        """
        from html import escape

        cues = [
            f"{_cue_time(start, '.')} --> {_cue_time(end, '.')}\n{escape(text, quote=False)}\n"
            for start, end, text in self._cues(width, lines, seconds)
        ]
        return "WEBVTT\n\n" + "\n".join(cues)

    def _cues(self, width: int, lines: int, seconds: float) -> Iterator[tuple[float, float, str]]:
        if width < 1 or lines < 1 or seconds <= 0:
            raise ValueError("width, lines and seconds must be positive")
        for part in self.segments:
            for cue in _split(part.words, width, lines, seconds):
                start = cue[0][0].start
                yield start, max(cue[-1][-1].end, start + 0.001), _wrap(cue, width)


@dataclass(frozen=True, slots=True)
class Partial:
    """What the speaker is saying right now. It replaces the previous partial text.

    Args:
        open: Words that were already corrected with more context.
        tail: The newest words, which change the most.
    """

    open: tuple[Word, ...]
    tail: tuple[Word, ...]
    kind: Literal["partial"] = field(default="partial", init=False)

    @property
    def text(self) -> str:
        """All words of the preview as one text."""
        return _render(self.open + self.tail).strip()


@dataclass(frozen=True, slots=True)
class Final:
    """A finished piece of speech. It takes the place of the partial text and stays.

    Args:
        words: The words with their times.
    """

    words: tuple[Word, ...]
    kind: Literal["final"] = field(default="final", init=False)

    @property
    def text(self) -> str:
        """The words as one text."""
        return _render(self.words).strip()


@dataclass(frozen=True, slots=True)
class Replace:
    """The whole text again, divided into paragraphs. It replaces everything before it.

    It comes at the end, and only from a model with a paragraph file.

    Args:
        words: All words of the session.
    """

    words: tuple[Word, ...]
    kind: Literal["replace"] = field(default="replace", init=False)

    @property
    def text(self) -> str:
        """The whole text with its paragraphs."""
        return _render(self.words).strip()


@dataclass(frozen=True, slots=True)
class TurnScore:
    """How likely it is that the speaker is done, sent at a pause.

    Args:
        at: Second of the pause.
        score: The score of the engine, higher when the speaker is probably done.
    """

    at: float
    score: float
    kind: Literal["turn_score"] = field(default="turn_score", init=False)


Event: TypeAlias = Partial | Final | Replace | TurnScore
"""What live recognition sends. Look at `event.kind` to tell them apart."""


@dataclass(frozen=True, slots=True)
class LanguageGuess:
    """The language that was heard.

    Args:
        language: Code of the language, such as `en`.
        score: Confidence from 0 to 1, compared with the other candidates.
    """

    language: str
    score: float

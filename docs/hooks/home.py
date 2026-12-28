"""Fill the home page, and the values that change with a release in every page."""

import html
import json
import re
from datetime import date
from pathlib import Path

import tomllib
from properdocs.exceptions import PluginError
from pygments import highlight
from pygments.formatters import HtmlFormatter
from pygments.lexers import PythonLexer

DOCS = Path(__file__).parent.parent
SNIPPETS = DOCS / "snippets"
PACKAGE = DOCS.parent / "aioasr"
VERSION = tomllib.loads((PACKAGE / "rust/Cargo.toml").read_text(encoding="utf-8"))["package"][
    "version"
]
PYTHON = tomllib.loads((DOCS.parent / "pyproject.toml").read_text(encoding="utf-8"))["project"][
    "requires-python"
].removeprefix(">=")
ASSETS = json.loads((PACKAGE / "_catalog.json").read_text(encoding="utf-8"))["assets"]
INSTALL = "pip install --pre aioasr" if re.search("[a-z]", VERSION) else "pip install aioasr"

NAMES = {
    "af": "Afrikaans", "am": "Amharic", "ar": "Arabic", "as": "Assamese", "az": "Azerbaijani", "ba": "Bashkir",
    "be": "Belarusian", "bg": "Bulgarian", "bn": "Bengali", "bs": "Bosnian", "cs": "Czech", "da": "Danish",
    "de": "German", "el": "Greek", "en": "English", "es": "Spanish", "et": "Estonian", "fa": "Persian",
    "fi": "Finnish", "fr": "French", "gu": "Gujarati", "he": "Hebrew", "hi": "Hindi", "hr": "Croatian",
    "hu": "Hungarian", "hy": "Armenian", "id": "Indonesian", "is": "Icelandic", "it": "Italian", "ja": "Japanese",
    "ka": "Georgian", "kk": "Kazakh", "km": "Khmer", "kn": "Kannada", "ko": "Korean", "ku": "Kurdish",
    "ky": "Kyrgyz", "lo": "Lao", "lt": "Lithuanian", "lv": "Latvian", "mk": "Macedonian", "ml": "Malayalam",
    "mn": "Mongolian", "mr": "Marathi", "ms": "Malay", "my": "Burmese", "nl": "Dutch", "no": "Norwegian",
    "or": "Odia", "pa": "Punjabi", "pl": "Polish", "pt": "Portuguese", "ro": "Romanian", "ru": "Russian",
    "si": "Sinhala", "sk": "Slovak", "sl": "Slovenian", "sq": "Albanian", "sr": "Serbian", "sv": "Swedish",
    "ta": "Tamil", "te": "Telugu", "tg": "Tajik", "th": "Thai", "tk": "Turkmen", "tr": "Turkish", "tt": "Tatar",
    "uk": "Ukrainian", "ur": "Urdu", "uz": "Uzbek", "vi": "Vietnamese", "yue": "Cantonese", "zh": "Chinese",
}  # fmt: skip

SCENES = (
    ("live", "Live captions", "Microphone"),
    ("words", "A recording", "talk.wav"),
    ("subtitles", "Subtitles", "talk.srt"),
)
RECORDINGS = (
    ("Voice message", 30),
    ("Podcast", 45 * 60),
    ("Meeting", 60 * 60),
    ("Audiobook", 10 * 60 * 60),
)
BOARD = (
    (
        ("Text from a file", "getting-started/quickstart/"),
        ("Text in the terminal", "guides/command-line/"),
    ),
    (("Subtitles for a video", "guides/subtitles/"), ("MP3, M4A and video files", "guides/files/")),
    (("Live captions", "guides/live/"), ("A web page with a microphone", "guides/web/")),
    (("A bot for voice messages", "guides/recipes/"), ("A queue of recordings", "guides/workers/")),
    (("Something that never goes online", "guides/models/#work-offline"),),
    (("I have a small server", "guides/small-servers/"),),
)
MARK = (
    '<g class="head"><path class="body" d="M136 68v68h-34v-9.1A68 68 0 1 1 136 68Z"/>'
    '<path class="eyes" d="M44 60a8 8 0 0 1 16 0v18a8 8 0 0 1-16 0zM80 60a8 8 0 0 1 16 0v18a8 8 0 0 1-16 0z"/>'
    '<g class="phones"><path fill="none" stroke="currentColor" stroke-width="14" d="M-6 68a74 74 0 0 1 148 0"/>'
    '<path fill="currentColor" d="M-6 44a15 15 0 0 1 15 15v24a15 15 0 0 1-30 0v-24a15 15 0 0 1 15-15z'
    'M142 44a15 15 0 0 1 15 15v24a15 15 0 0 1-30 0v-24a15 15 0 0 1 15-15z"/></g></g>'
)


def models():
    """The model that is picked for each language: the first in the catalog that has it."""
    found = {}
    for name, asset in ASSETS.items():
        for code in asset.get("languages", ()):
            found.setdefault(code.split("-")[0], (name, asset["bytes"]))
    return found


def speed():
    return json.loads((SNIPPETS / "speed.json").read_text(encoding="utf-8"))


def install():
    return (
        '<div class="install highlight no-copy"><pre><code>'
        f'<span class="prompt" aria-hidden="true">$ </span>{INSTALL}</code></pre>'
        f'<button type="button" class="install-copy" data-copy="{INSTALL}">Copy</button></div>'
    )


def mark():
    return f'<svg class="mark" viewBox="-21 -13 178 149" aria-hidden="true">{MARK}</svg>'


def code_lines(source, lexer):
    marked = highlight(source, lexer, HtmlFormatter(nowrap=True)).rstrip("\n")
    return "".join(
        f'<span class="ln" data-n="{number}">{line or " "}\n</span>'
        for number, line in enumerate(marked.split("\n"), 1)
    )


def stage():
    demo = json.loads((SNIPPETS / "demo.json").read_text(encoding="utf-8"))
    tabs, panels = [], []
    for index, (name, title, state) in enumerate(SCENES):
        source = (SNIPPETS / f"{name}.py").read_text(encoding="utf-8")
        tabs.append(
            f'<button type="button" role="tab" id="stage-tab-{name}" data-name="{name}" data-state="{state}"'
            f' aria-controls="stage-{name}" aria-selected="{str(not index).lower()}"'
            f"{' tabindex=-1' if index else ''}>{title}</button>"
        )
        panels.append(
            f'<div role="tabpanel" id="stage-{name}" class="code highlight no-copy" aria-labelledby="stage-tab-{name}"'
            f' tabindex="0"{" hidden" if index else ""}><pre><code>{code_lines(source, PythonLexer())}</code></pre></div>'
        )
    bars = "".join(f'<i style="--h:{max(peak, 0.06)}"></i>' for peak in demo["peaks"])
    # Without scripts the page shows the finished text
    text = " ".join(event[2] for event in demo["live"] if event[1] == "final")
    data = json.dumps(demo, ensure_ascii=False, separators=(",", ":")).replace("</", "<\\/")
    return (
        '<section class="stage" data-tabs aria-label="Programs written with aioasr">'
        f'<div class="stage-tabs" role="tablist" aria-label="Examples">{"".join(tabs)}</div>'
        f'<div class="stage-code">{"".join(panels)}</div>'
        '<div class="deck"><p class="deck-state"><span class="light" aria-hidden="true"></span>'
        f"<span>{SCENES[0][2]}</span></p>"
        f'<div class="deck-text" aria-live="off" tabindex="0">{html.escape(text)}</div>'
        f'<div class="wave" role="slider" tabindex="0" aria-label="Position in the clip" aria-valuemin="0" '
        f'aria-valuemax="{demo["duration"]}" aria-valuenow="0">{bars}</div>'
        '<div class="deck-keys"><button type="button" class="play" aria-pressed="false">'
        '<svg viewBox="0 0 20 20" aria-hidden="true"><path class="fill go" d="M5.5 3.2v13.6L17 10z"/>'
        '<path class="fill stop" d="M5 4h3.6v12H5zM11.4 4H15v12h-3.6z"/></svg><span>Play the clip</span></button>'
        f'<span class="deck-time"><b>0.0</b> of {demo["duration"]:.1f} s</span></div></div>'
        '<p class="stage-note">A recorded run of the real library. The clip is from '
        '<a href="https://www.openslr.org/12">LibriSpeech</a>, '
        '<a href="https://creativecommons.org/licenses/by/4.0/">CC BY 4.0</a>.</p>'
        '<audio src="assets/demo/water.mp3" preload="none"></audio>'
        f'<script type="application/json" class="demo-data">{data}</script></section>'
    )


def spoken(seconds):
    """120 -> 2 minutes. The script has the same rule."""
    if seconds < 10:
        return f"{seconds:.1f} s"
    if seconds < 90:
        return f"{seconds:.0f} s"
    return f"{int(seconds // 60)} min {int(seconds % 60)} s"


def race():
    """How long recordings take, on the setups that were measured."""
    data = speed()
    chosen = RECORDINGS[2]
    options = "".join(
        f'<label><input type="radio" name="length" value="{seconds}"'
        f"{' checked' if seconds == chosen[1] else ''}><span>{name}</span></label>"
        for name, seconds in RECORDINGS
    )
    slowest = min(row["speed"] for row in data["setups"])
    rows = "".join(
        f'<li data-speed="{row["speed"]}"><span class="race-name">{html.escape(row["name"])}'
        f"<small>{html.escape(row['note'])}</small></span>"
        f'<span class="race-bar"><i style="--part:{slowest / row["speed"]:.4f}"></i>'
        f"<b>{spoken(chosen[1] / row['speed'])}</b></span></li>"
        for row in data["setups"]
    )
    return (
        f'<div class="race"><fieldset><legend>Recording</legend>{options}</fieldset>'
        f'<p class="race-title">Time to write down <b>1 hour</b> of speech</p><ol>{rows}</ol>'
        f'<p class="race-note">Calculated from speeds measured on {html.escape(data["machine"])}. '
        '<a href="guides/performance/">How it was measured</a></p></div>'
    )


def languages():
    found = models()
    data = [
        [code, NAMES[code], name, round(size / 1e6)]
        for code, (name, size) in sorted(found.items(), key=lambda item: NAMES[item[0]])
    ]
    items = "".join(
        f'<li{" class=on" if code == "ar" else ""}><button type="button" data-code="{code}"><b>{code}</b>{name}</button></li>'
        for code, name, _, _ in data
    )
    return (
        '<div class="editor"><label class="editor-line"><span class="k">await</span> asr.text(<span class="s">"clip.wav"</span>, '
        'language=<span class="s">"</span><input type="text" value="ar" spellcheck="false" autocomplete="off" '
        'autocapitalize="off" aria-label="Type a language or its code" size="9"><span class="s">"</span>)</label>'
        f'<ul class="complete" aria-label="Languages">{items}</ul>'
        '<p class="complete-doc" role="status"></p>'
        f'<script type="application/json">{json.dumps(data, separators=(",", ":"))}</script></div>'
    )


def board():
    rows = "".join(
        '<div class="row">'
        + "".join(f'<a href="{url}">{html.escape(text)}</a>' for text, url in row)
        + "</div>"
        for row in BOARD
    )
    return (
        f'<svg class="mark small" viewBox="-21 -13 178 149" aria-hidden="true">{MARK}</svg>'
        f'<div class="board-text"><h2>What do you want to hear?</h2><nav aria-label="Guides">{rows}</nav></div>'
    )


def language_table():
    """All languages, with the model each one uses."""
    rows = [
        f"| {NAMES[code]} | `{code}` | `{name}` | {size / 1e6:.0f} MB |"
        for code, (name, size) in sorted(models().items(), key=lambda item: NAMES[item[0]])
    ]
    return "\n".join(["| Language | Code | Model | Download |", "| --- | --- | --- | --- |", *rows])


def speed_table():
    rows = [f"| {r['name']}, {r['note']} | {r['speed']:.0f}x |" for r in speed()["setups"]]
    return "\n".join(["| Setup | Speed |", "| --- | --- |", *rows])


def small_table():
    """One core, as the slower processors have it."""
    data = speed()
    names = {"one": "With AVX2 and VNNI", "avx": "Without AVX2", "old": "Without AVX"}
    load = {"one": "live_cpu", "avx": "live_cpu_avx", "old": "live_cpu_old"}
    rows = [
        f"| {names[r['id']]} | {r['speed']:.0f}x | {data['values'][load[r['id']]]}% |"
        for r in data["setups"]
        if r["id"] in names
    ]
    return "\n".join(
        ["| Processor | Recordings | A live speaker uses |", "| --- | --- | --- |", *rows]
    )


PARTS = {
    "install": install,
    "mark": mark,
    "stage": stage,
    "race": race,
    "languages": languages,
    "board": board,
}


def values():
    data = speed()
    by_name = {row["id"]: row["speed"] for row in data["setups"]}
    return {
        "install": INSTALL,
        "version": VERSION,
        "python": PYTHON,
        "languages": str(len(models())),
        "models": str(sum("languages" in asset for asset in ASSETS.values())),
        "language_table": language_table(),
        "speed_table": speed_table(),
        "small_table": small_table(),
        "machine": data["machine"],
        "minute": f"{60 / by_name['one']:.1f}",
        **{f"speed_{name}": f"{value:.0f}" for name, value in by_name.items()},
        **{name: str(value) for name, value in data["values"].items()},
    }


def on_config(config):
    config.copyright = f"© {date.today().year} {config.site_author}, GPL-3.0-or-later"
    return config


def on_page_content(content, page, config, files):
    """The parts are added after Markdown ran, it would change their HTML."""

    def fill(match):
        name = match.group(1)
        if name not in PARTS:
            raise PluginError(f"{page.file.src_uri} asks for an unknown part: {name}")
        return PARTS[name]()

    return re.sub(r"<!-- home:([\w-]+) -->", fill, content)


def on_page_markdown(markdown, page, config, files):
    known = values()

    def fill(match):
        name = match.group(1)
        if name not in known:
            raise PluginError(f"{page.file.src_uri} asks for an unknown value: {name}")
        return known[name]

    return re.sub(r"\{\{ (\w+) \}\}", fill, markdown)

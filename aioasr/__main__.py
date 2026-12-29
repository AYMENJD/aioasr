"""The command `aioasr`, which is also `python -m aioasr`."""

from __future__ import annotations

import argparse
import asyncio
import glob
import json
import logging
import os
import shutil
import sys
import tempfile
from collections.abc import Awaitable, Callable, Sequence
from importlib.metadata import version
from pathlib import Path

import aioasr as asr

from ._models import _CODES, _model_for

_FORMATS = ("txt", "srt", "vtt", "json")
_COMMANDS = """\
commands:
  aioasr languages         list the languages and their codes
  aioasr models            list the models, their languages and where they are kept
  aioasr download en ar    download models now, to work offline later
  aioasr bench talk.wav    measure the speed of this machine

examples:
  aioasr talk.wav -l en
  aioasr talk.mp4 -l en -o talk.srt
  aioasr *.mp3 -l en -o texts/
"""


def _json(talk: asr.Result) -> str:
    data = {
        "language": talk.language,
        "duration": round(talk.duration, 3),
        "text": talk.text,
        "segments": [
            {
                "start": round(part.start, 3),
                "end": round(part.end, 3),
                "text": part.text,
                "words": [
                    {
                        "text": word.text,
                        "start": round(word.start, 3),
                        "end": round(word.end, 3),
                        "join": word.join,
                    }
                    for word in part.words
                ],
            }
            for part in talk.segments
        ],
    }
    return json.dumps(data, ensure_ascii=False, indent=2) + "\n"


def _render(talk: asr.Result, form: str) -> str:
    if form == "srt":
        return talk.to_srt()
    if form == "vtt":
        return talk.to_vtt()
    if form == "json":
        return _json(talk)
    return talk.text + "\n"


def _explain(error: Exception) -> str:
    """Say what to do in terms of the command and not of the library."""
    if isinstance(error, asr.LanguageDetectionError):
        return "the language is not clear, name it with --language"
    if isinstance(error, asr.ModelNotCachedError):
        missing = str(error).partition(";")[0]
        what = " --detect" if missing.startswith("tinylid") else ""
        return f"{missing}, get it with `aioasr download{what}`"
    if isinstance(error, OSError) and error.strerror:
        return error.strerror
    return (
        str(error)
        .replace("ModelCache.list()", "`aioasr models`")
        .replace("aioasr.LANGUAGES", "`aioasr languages`")
    )


class _Status(logging.Handler):
    """Messages on stderr, and a line for the running download if a person can see it."""

    _line = ""

    def _draw(self, line: str) -> None:
        if line != self._line:
            # Spaces instead of an escape code, which old consoles of Windows would print
            print(f"\r{line:<{len(self._line)}}", end="" if line else "\r", file=sys.stderr)
            sys.stderr.flush()
            self._line = line

    def progress(self, model: str, done: int, total: int) -> None:
        if sys.stderr.isatty():
            share = done * 100 // total
            self._draw(f"{model} {share}% of {total / 1e6:.1f} MB" if done < total else "")

    def say(self, message: str) -> None:
        self._draw("")
        print(message, file=sys.stderr)

    def emit(self, record: logging.LogRecord) -> None:
        self.say(record.getMessage())


_status = _Status()


def _complain(message: str) -> None:
    _status.say(f"aioasr: {message}")


async def _convert(ffmpeg: str, path: Path, output: Path) -> None:
    """Let ffmpeg write the sound of a file as WAV."""
    process = await asyncio.create_subprocess_exec(
        *(ffmpeg, "-nostdin", "-v", "error"),
        *("-i", f"file:{path}"),  # Never a URL or an option, whatever the name is
        *("-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-f", "wav", str(output)),
        stdout=asyncio.subprocess.DEVNULL,
        stderr=asyncio.subprocess.PIPE,
    )
    try:
        _, problem = await process.communicate()
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()
    if process.returncode:
        lines = problem.decode(errors="replace").strip().splitlines()
        raise asr.AudioError(f"ffmpeg cannot read it: {lines[-1] if lines else 'unknown error'}")


async def _each(
    files: Sequence[Path],
    targets: Sequence[Path | None],
    form: str,
    workers: int,
    recognize: Callable[[Path], Awaitable[asr.Result]],
) -> int:
    """Recognize the files and write each text in the order of the files."""
    free = asyncio.Semaphore(workers)

    async def one(path: Path) -> asr.Result:
        async with free:
            try:
                return await recognize(path)
            except asr.AudioError as error:
                # ffmpeg reads some rare formats that aioasr does not
                ffmpeg = shutil.which("ffmpeg")
                if not path.is_file():
                    raise
                if ffmpeg is None:
                    raise asr.AudioError(
                        f"{error}, and ffmpeg is not installed to try it"
                    ) from error
            with tempfile.TemporaryDirectory(prefix="aioasr-") as folder:
                sound = Path(folder) / "sound.wav"
                await _convert(ffmpeg, path, sound)
                return await recognize(sound)

    failed = 0
    tasks = [asyncio.create_task(one(path)) for path in files]
    try:
        for path, target, task in zip(files, targets, tasks, strict=True):
            try:
                text = _render(await task, form)
                if target is not None:
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_text(text, encoding="utf-8")
            except (asr.ASRError, OSError) as error:
                failed += 1
                _complain(f"{path}: {_explain(error).removeprefix(f'{path}: ')}")
                continue
            if target is not None:
                print(f"{path} -> {target}", file=sys.stderr)
            else:
                print(text if len(files) == 1 else f"{path}: {text}", end="", flush=True)
    finally:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
    return 1 if failed else 0


async def _transcribe(
    args: argparse.Namespace, files: Sequence[Path], targets: Sequence[Path | None], form: str
) -> int:
    cache = asr.ModelCache(args.cache, on_progress=_status.progress)
    options = asr.DecodeOptions(hotwords=tuple(args.hotword))
    if args.language is None and args.model is None:

        async def detect(path: Path) -> asr.Result:
            return await asr.recognize(
                path, cache=cache, download=not args.offline, options=options
            )

        return await _each(files, targets, form, 1, detect)
    async with asr.open(
        args.model,
        language=args.language,
        download=not args.offline,
        cache=cache,
        workers=args.workers or 1,
        threads=args.threads,
    ) as speech:
        return await _each(
            files,
            targets,
            form,
            args.workers or 1,
            lambda path: speech.recognize(path, options=options),
        )


def _expand(names: Sequence[str]) -> list[Path]:
    """The shell of Windows passes `*.wav` on as it is."""
    paths = []
    for name in names:
        found = sorted(glob.glob(name)) if os.name == "nt" and not Path(name).exists() else []
        paths += [Path(item) for item in found or [name]]
    return paths


def _targets(
    parser: argparse.ArgumentParser, files: Sequence[Path], output: str | None, form: str | None
) -> tuple[list[Path | None], str]:
    """Where each text goes, and in which format."""
    if output is None:
        if len(files) > 1 and form not in (None, "txt"):
            parser.error(f"several files as {form} need a folder: --output FOLDER")
        return [None] * len(files), form or "txt"
    place = Path(output)
    if len(files) > 1 or place.is_dir() or output.endswith(("/", os.sep)):
        if place.exists() and not place.is_dir():
            parser.error(f"several files need a folder, and {output} is a file")
        form = form or "txt"
        targets = [place / f"{path.stem}.{form}" for path in files]
    else:
        suffix = place.suffix[1:].lower()
        form = form or (suffix if suffix in _FORMATS else "txt")
        targets = [place]
    seen = {path.resolve() for path in files}
    for target in targets:
        if target.resolve() in seen:
            parser.error(f"{target} is a recording or would be written twice")
        seen.add(target.resolve())
    return list(targets), form


def _cache_option(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--cache", metavar="FOLDER", help="keep the models in this folder")


def _positive(value: str) -> int:
    number = int(value)
    if not 1 <= number <= 64:
        raise ValueError
    return number


_positive.__name__ = "number from 1 to 64"  # argparse puts it into its message


def _text(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="aioasr",
        description="Turn speech into text on this machine.",
        epilog=_COMMANDS,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("files", nargs="+", metavar="FILE", help="audio or video files")
    parser.add_argument(
        "-l", "--language", help="such as en or English; detected if you leave it out"
    )
    parser.add_argument("-f", "--format", choices=_FORMATS, help="default: from --output, or txt")
    parser.add_argument("-o", "--output", metavar="PATH", help="file, or folder for several files")
    parser.add_argument(
        "--hotword", action="append", default=[], metavar="PHRASE", help="a name to expect"
    )
    parser.add_argument("-w", "--workers", type=_positive, help="files at once (default: 1)")
    parser.add_argument("--threads", type=_positive, help="threads for each file")
    parser.add_argument("--model", metavar="ID", help="default: chosen by --language")
    _cache_option(parser)
    parser.add_argument("--offline", action="store_true", help="never download a model")
    parser.add_argument("--version", action="version", version=f"aioasr {version('aioasr')}")
    args = parser.parse_args(argv)
    if args.language is None and args.model is None and (args.workers or args.threads):
        parser.error("--workers and --threads need --language")
    files = _expand(args.files)
    targets, form = _targets(parser, files, args.output, args.format)
    return asyncio.run(_transcribe(args, files, targets, form))


def _languages(argv: Sequence[str]) -> int:
    argparse.ArgumentParser(
        prog="aioasr languages", description="List the languages and their codes."
    ).parse_args(argv)
    for code, name in asr.LANGUAGES.items():
        scripts = ", ".join(item for item in _CODES if item.startswith(f"{code}-"))
        print(f"{code:<4} {name}{f' ({scripts})' if scripts else ''}")
    return 0


def _models(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="aioasr models", description="List the models that can be downloaded."
    )
    _cache_option(parser)
    cache = asr.ModelCache(parser.parse_args(argv).cache)
    width = max(len(model.id) for model in cache.list())
    for model in cache.list():
        size = f"{model.download_bytes / 1e6:.0f} MB"
        print(f"{model.id:<{width}}  {size}  {' '.join(model.languages)}")
    print(f"\nThey are kept in {cache.root}")
    return 0


def _download(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="aioasr download", description="Download models now, to work offline later."
    )
    parser.add_argument("languages", nargs="*", metavar="LANGUAGE", help="such as en")
    parser.add_argument("--model", action="append", default=[], metavar="ID", help="by its name")
    parser.add_argument(
        "--detect", action="store_true", help="also the model that detects languages"
    )
    _cache_option(parser)
    args = parser.parse_args(argv)
    if not (args.languages or args.model or args.detect):
        parser.error("name a language, such as en")
    cache = asr.ModelCache(args.cache, on_progress=_status.progress)

    async def fetch() -> None:
        names = [_model_for(language).id for language in args.languages] + args.model
        for name in dict.fromkeys(names):
            await cache.download(name)
        if args.detect:
            await cache.download_lid()

    asyncio.run(fetch())
    print(f"Ready in {cache.root}")
    return 0


def _bench(argv: Sequence[str]) -> int:
    from .bench import main as bench

    bench(argv, prog="aioasr bench", on_progress=_status.progress)
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    """Run the command and return its exit code."""
    argv = sys.argv[1:] if argv is None else argv
    if os.name == "nt" and not sys.stdout.isatty() and hasattr(sys.stdout, "reconfigure"):
        # Windows would write a file or a pipe in a code page that lacks most languages
        sys.stdout.reconfigure(encoding="utf-8")
    log = logging.getLogger("aioasr")
    log.addHandler(_status)
    log.setLevel(logging.INFO)  # Shows the downloads
    commands = {"languages": _languages, "models": _models, "download": _download, "bench": _bench}
    try:
        if argv and argv[0] in commands:
            code = commands[argv[0]](argv[1:])
        else:
            code = _text(argv or ["--help"])
        sys.stdout.flush()
        return code
    except BrokenPipeError:  # The reader has enough, as in `aioasr ... | head`
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        return 1
    except (asr.ASRError, OSError, ValueError) as error:
        _complain(_explain(error))
        return 1
    except KeyboardInterrupt:
        return 130
    finally:
        _status.progress("", 1, 1)  # Leaves a clean line, also after Ctrl+C
        log.removeHandler(_status)


if __name__ == "__main__":
    sys.exit(main())

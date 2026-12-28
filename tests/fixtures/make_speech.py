"""Create the openly redistributable speech fixture using Flite's SLT voice."""

import argparse
from ctypes import CDLL, c_char_p, c_float, c_void_p
from ctypes.util import find_library
from pathlib import Path
from subprocess import run
from tempfile import TemporaryDirectory

SCRIPT = "The quiet library opens early. We walked home before the rain began."


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    library = find_library("flite")
    voice_library = find_library("flite_cmu_us_slt")
    if not library or not voice_library:
        raise SystemExit("Install the Flite library and its CMU US SLT voice.")
    flite = CDLL(library)
    voice = CDLL(voice_library)
    flite.flite_init()
    voice.register_cmu_us_slt.argtypes = [c_char_p]
    voice.register_cmu_us_slt.restype = c_void_p
    handle = voice.register_cmu_us_slt(None)
    flite.flite_text_to_speech.argtypes = [c_char_p, c_void_p, c_char_p]
    flite.flite_text_to_speech.restype = c_float
    with TemporaryDirectory() as tmp:
        speech = Path(tmp) / "speech.wav"
        if flite.flite_text_to_speech(SCRIPT.encode(), handle, str(speech).encode()) <= 0:
            raise RuntimeError("Flite could not render the fixture.")
        run(
            [
                "ffmpeg",
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-i",
                str(speech),
                "-af",
                "adelay=200:all=true,apad=pad_dur=0.6",
                "-ar",
                "16000",
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                str(args.output),
            ],
            check=True,
        )


if __name__ == "__main__":
    main()

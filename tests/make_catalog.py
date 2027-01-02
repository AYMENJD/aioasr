"""Write `aioasr/_catalog.json`, the list of models inside the package, from tinyasr's models.json.

Run `python tests/make_catalog.py`. It reads the start of every new model file for the languages
it knows, which is about 200 KB for each.
"""

from __future__ import annotations

import json
import re
import zlib
from pathlib import Path
from urllib.request import Request, urlopen

REPO = "TelegramMessenger/TinyASR"
TARGET = Path(__file__).parents[1] / "aioasr" / "_catalog.json"
# Models that aioasr picked for a language before it followed models.json. A copy on the disk of a
# user works until the new one is there, and opening it by its name still works.
BEFORE = {"models/en-es-it-pt.tzf.gz": ["en"], "models/en-fa.tzf.gz": ["fa"]}


def read(url: str, size: int | None = None) -> bytes:
    headers = {"Range": f"bytes=0-{size - 1}"} if size else {}
    with urlopen(Request(url, headers=headers), timeout=60) as response:
        return response.read()


def known(url: str) -> list[str]:
    """The languages in the settings of a model file: `lang.0`, `lang.1` and so on."""
    head = zlib.decompressobj(31).decompress(read(url, 200_000))
    codes: list[str] = []
    while True:
        key = f"lang.{len(codes)}".encode()
        at = head.find(len(key).to_bytes(2, "little") + key)
        if at < 0:
            return codes
        at += 2 + len(key)
        size = int.from_bytes(head[at : at + 2], "little")
        code = head[at + 2 : at + 2 + size].decode()
        assert re.fullmatch(r"[a-z]{2,3}([-_][^\W_]+)*", code), (url, code)
        codes.append(code.replace("_", "-"))


def main() -> None:
    info = json.loads(read(f"https://huggingface.co/api/models/{REPO}?blobs=true"))
    base = f"https://huggingface.co/{REPO}/resolve/"
    files = {item["rfilename"]: item for item in info["siblings"]}
    listed = json.loads(read(f"{base}{info['sha']}/models.json"))
    old = {item["path"]: item for item in json.loads(TARGET.read_text("utf-8")).get("models", ())}
    offers = [(item["model"].removeprefix(f"{base}main/"), item) for item in listed]
    offers += [
        (path, {"languages": [], "version": 10}) for path in BEFORE if path not in dict(offers)
    ]
    models = []
    for path, offer in offers:
        blob = files[path]["lfs"]
        model = {
            "path": path,
            "languages": offer["languages"],
            "version": offer["version"],
            "bytes": blob["size"],
            "sha256": blob["sha256"],
        }
        if path.endswith(".tzf.gz"):
            same = old.get(path, {}).get("sha256") == blob["sha256"]
            codes = old[path]["knows"] if same else known(f"{base}{info['sha']}/{path}")
            spelling = {code.lower(): code for code in offer["languages"]}  # A file has `sr_latn`
            model["knows"] = [spelling.get(code.lower(), code) for code in codes]
            missing = set(offer["languages"]) - set(model["knows"])
            assert not missing, (path, missing)
        if path in BEFORE:
            model["before"] = BEFORE[path]
        models.append(model)
        print(path, *model.get("knows", ()))
    lines = ",\n".join(f"    {json.dumps(model, ensure_ascii=False)}" for model in models)
    TARGET.write_text(
        f'{{\n  "revision": "{info["sha"]}",\n  "models": [\n{lines}\n  ]\n}}\n', "utf-8"
    )


if __name__ == "__main__":
    main()

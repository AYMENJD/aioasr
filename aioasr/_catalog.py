"""The list of models: the one inside the package, and the newer one of the tinyasr project.

tinyasr describes the format and the rules in its INTEGRATION.md. This file does no network.
"""

from __future__ import annotations

import json
import os
import re
import tempfile
from collections.abc import Iterable, Iterator, Mapping
from dataclasses import asdict, dataclass, replace
from importlib.resources import files
from pathlib import Path
from typing import Any

from . import _native

REPO = "TelegramMessenger/TinyASR"
BASE = f"https://huggingface.co/{REPO}/resolve"
LIST = f"{BASE}/main/models.json"
FILES = f"https://huggingface.co/api/models/{REPO}?blobs=true"
VAD, LID, PARAGRAPHS = "silero-vad", "tinylid", "tinypar"
_NAME = "models.json"
# It becomes part of an address and of the path of a file
_PATH = re.compile(r"(?:\w[\w.-]*/)*\w[\w.-]*\.gz", re.ASCII)


@dataclass(frozen=True, slots=True)
class Asset:
    """A file of the repository. Another path means another model, never a change of this one."""

    path: str
    languages: tuple[str, ...]  # It is the choice for these, if no other has a higher version
    version: int  # The lowest version of the engine that reads it
    bytes: int
    sha256: str
    revision: str
    knows: tuple[str, ...] = ()  # All languages in the file, empty if we never looked
    before: tuple[str, ...] = ()  # It was the choice for these earlier

    def __post_init__(self) -> None:
        if not (
            _PATH.fullmatch(self.path)
            and re.fullmatch(r"[0-9a-f]{64}", self.sha256)
            and re.fullmatch(r"[0-9a-f]{40}", self.revision)
            and isinstance(self.version, int)
            and isinstance(self.bytes, int)
            and self.bytes > 0
        ):
            raise ValueError(f"unexpected model {self.path}")

    @property
    def id(self) -> str:
        return Path(self.path).name.removesuffix(".gz").removesuffix(".tzf")

    @property
    def speech(self) -> bool:
        return self.path.endswith(".tzf.gz")


@dataclass(frozen=True, slots=True)
class Offer:
    """An entry of models.json."""

    path: str
    languages: tuple[str, ...]
    version: int


def _base(code: str) -> str:
    return code.partition("-")[0]


def _offers(code: str, codes: Iterable[str]) -> bool:
    return any(code in (item, _base(item)) for item in codes)


class Catalog:
    """Models, and which one is the choice for a language."""

    def __init__(self, assets: Iterable[Asset], checked: float = 0.0) -> None:
        # A newer engine may have left models that this one cannot read
        self.assets = tuple(item for item in assets if item.version <= _native.ENGINE_VERSION)
        self.checked = checked
        best: dict[str, Asset] = {}
        for asset in self.assets:
            for code in asset.languages:
                if code not in best or asset.version > best[code].version:
                    best[code] = asset
        codes = [code for code, asset in best.items() if asset.speech]
        for code in codes:
            best.setdefault(_base(code), best[code])  # `zh` is the first of `zh-Hans`, `zh-Hant`
        self.best: Mapping[str, Asset] = best
        self.codes = tuple(code for code, asset in best.items() if asset.speech)
        self.bases = tuple(dict.fromkeys(_base(code) for code in self.codes))

    def find(self, model_id: str) -> Asset | None:
        """A speech model by its name."""
        found = (item for item in self.assets if item.speech and item.id == model_id)
        return max(found, key=lambda item: item.version, default=None)

    def choices(self, code: str) -> Iterator[Asset]:
        """The model for a code, and then those that were it earlier."""
        best = self.best.get(code)
        if best is not None:
            yield best
        earlier = (
            item
            for item in self.assets
            if item is not best and _offers(code, (*item.languages, *item.before))
        )
        yield from sorted(earlier, key=lambda item: -item.version)

    def follow(
        self,
        offers: Iterable[Offer],
        known: Iterable[Asset] = (),
        *,
        checked: float = 0.0,
    ) -> Catalog:
        """The catalog after a change of the list. Models that left it stay known."""
        have: dict[str, Asset] = {}
        lost: dict[str, tuple[str, ...]] = {}
        for item in (*self.assets, *known):
            have[item.path] = item
            codes = (*lost.get(item.path, ()), *item.languages, *item.before)
            lost[item.path] = tuple(dict.fromkeys(codes))
        assets = []
        for offer in offers:
            if item := have.get(offer.path):
                before = tuple(code for code in lost[offer.path] if code not in offer.languages)
                assets.append(
                    replace(item, languages=offer.languages, version=offer.version, before=before)
                )
        listed = {item.path for item in assets}
        assets += [
            replace(item, languages=(), before=lost[path])
            for path, item in have.items()
            if path not in listed
        ]
        return Catalog(assets, checked)


def _builtin() -> Catalog:
    data = json.loads(files("aioasr").joinpath("_catalog.json").read_text(encoding="utf-8"))
    return Catalog(_asset({"revision": data["revision"], **item}) for item in data["models"])


def _asset(data: dict[str, Any]) -> Asset:
    return Asset(
        data["path"],
        tuple(data["languages"]),
        data["version"],
        data["bytes"],
        data["sha256"],
        data["revision"],
        tuple(data.get("knows", ())),
        tuple(data.get("before", ())),
    )


BUILTIN = _builtin()


def parse(data: Any) -> list[Offer]:
    """Read models.json, without entries for a newer engine and those we do not understand."""
    offers = []
    for item in data if isinstance(data, list) else ():
        try:
            link, version = item["model"], item["version"]
            codes = tuple(code.replace("_", "-") for code in item["languages"])
            path = link.removeprefix(f"{BASE}/main/")  # Only files of the same repository
            if _PATH.fullmatch(path) and version <= _native.ENGINE_VERSION:
                offers.append(Offer(path, codes, version))
        except (KeyError, TypeError, AttributeError):
            continue
    if not any(offer.path.endswith(".tzf.gz") for offer in offers):
        raise ValueError("the list of models has no model for this version of aioasr")
    return offers


def describe(data: Any, offers: Iterable[Offer]) -> list[Asset]:
    """Size, SHA-256 and revision of new files, from what Hugging Face says about them."""
    blobs = {item["rfilename"]: item.get("lfs") for item in data["siblings"]}
    return [
        Asset(offer.path, (), offer.version, blob["size"], blob["sha256"], data["sha"])
        for offer in offers
        if (blob := blobs.get(offer.path))
    ]


def _stamp() -> list[object]:
    """Changes with every update of aioasr that brings another list or engine."""
    first = BUILTIN.assets[0]
    return [first.revision, len(BUILTIN.assets), _native.ENGINE_VERSION]


def load(root: Path) -> Catalog:
    """The newest list that is known without the network."""
    try:
        data = json.loads((root / _NAME).read_text(encoding="utf-8"))
        saved = Catalog(map(_asset, data["models"]), float(data["checked"]))
        if data["stamp"] == _stamp():
            return saved
    except (OSError, ValueError, TypeError, KeyError, AttributeError):
        return BUILTIN
    # aioasr was updated since. Its own list may be the newer one, until we look again
    offers = [Offer(item.path, item.languages, item.version) for item in BUILTIN.assets]
    return saved.follow(offers, BUILTIN.assets)


def save(root: Path, catalog: Catalog) -> None:
    data = {
        "checked": catalog.checked,
        "stamp": _stamp(),
        "models": [asdict(item) for item in catalog.assets],
    }
    with tempfile.TemporaryDirectory(dir=root, prefix=".list-") as work:
        stage = Path(work) / _NAME
        stage.write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding="utf-8")
        os.replace(stage, root / _NAME)

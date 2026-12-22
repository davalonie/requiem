"""The image installs only ``requirements.lock``: everything the helper imports, and nothing of the 0.X server."""
from importlib import metadata
from pathlib import Path

from packaging.requirements import Requirement
from packaging.utils import canonicalize_name

HERE = Path(__file__).resolve().parent
DIRECT = ("yt-dlp", "ytmusicapi", "requests")


def pinned(path: Path) -> dict[str, str]:
    lines = [li for li in path.read_text().splitlines() if li and not li.startswith("#")]
    return {canonicalize_name(name): version for name, version in (li.split("==") for li in lines)}


def test_it_holds_the_whole_graph_and_nothing_else():
    seen, pending = set(), list(DIRECT)
    while pending:
        name = canonicalize_name(pending.pop())
        if name in seen:
            continue
        seen.add(name)
        for raw in metadata.requires(name) or []:
            needed = Requirement(raw)
            if not needed.marker or needed.marker.evaluate({"extra": ""}):
                pending.append(needed.name)
    assert set(pinned(HERE / "requirements.lock")) == seen


def test_the_versions_are_the_ones_0x_was_compared_with():
    reference = pinned(HERE.parents[1] / "middleware" / "requirements.lock")
    ours = pinned(HERE / "requirements.lock")
    assert {name: reference[name] for name in ours} == ours

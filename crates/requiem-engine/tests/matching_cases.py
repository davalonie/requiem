"""Writes matching_cases.json: what 0.X's matcher (middleware/homelab/matcher.py) answers for
each case, so that tests/matching.rs can require the Rust port to answer the same.

Run from the repository root with the backend's environment:
`.venv/bin/python crates/requiem-engine/tests/matching_cases.py`.
"""

import json
import random
import sys
from difflib import SequenceMatcher
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "middleware"))

from homelab import matcher  # noqa: E402
from homelab.models import Track  # noqa: E402


def yt(ident, title, artist, album="", duration=None, isrc=None, mbid=None):
    return {"source": "youtube", "source_id": ident, "title": title, "artist": artist, "album": album,
            "duration": duration, "isrc": isrc, "recording_mbid": mbid}


def want(title, artist, album="", duration=None, isrc=None, mbid=None):
    return {"title": title, "artist": artist, "album": album, "duration": duration, "isrc": isrc,
            "recording_mbid": mbid}


MBID_A = "6f1d0c1e-1111-4111-8111-111111111111"
MBID_B = "6f1d0c1e-2222-4222-8222-222222222222"

CASES = [
    ("exact one", want("Brisa", "Faro Sur", "Costa", 200), [yt("v1", "Brisa", "Faro Sur", "Costa", 201)]),
    ("exact no album", want("Brisa", "Faro Sur", "", 200), [yt("v1", "Brisa", "Faro Sur", "", 199)]),
    ("no durations", want("Brisa", "Faro Sur"), [yt("v1", "Brisa", "Faro Sur")]),
    ("duration differs", want("Brisa", "Faro Sur", duration=200), [yt("v1", "Brisa", "Faro Sur", duration=230)]),
    ("two equal", want("Brisa", "Faro Sur", duration=200),
     [yt("v1", "Brisa", "Faro Sur", duration=200), yt("v2", "Brisa", "Faro Sur", duration=201)]),
    ("live vs studio", want("Brisa", "Faro Sur", duration=200),
     [yt("v1", "Brisa (Live)", "Faro Sur", duration=200), yt("v2", "Brisa", "Faro Sur", duration=200)]),
    ("live wanted", want("Brisa (En directo)", "Faro Sur", "Gira", 240),
     [yt("v1", "Brisa (Live)", "Faro Sur", "Gira", 241), yt("v2", "Brisa", "Faro Sur", "", 200)]),
    ("live other album", want("Brisa (Live)", "Faro Sur", "Gira", 240),
     [yt("v1", "Brisa (Live)", "Faro Sur", "Otra gira", 241)]),
    ("feat in title", want("Luz (feat. Mar)", "Ola Lenta", duration=180),
     [yt("v1", "Luz", "Ola Lenta, Mar", duration=181)]),
    ("feat tail vs list", want("Luz feat. Mar", "Ola Lenta", duration=180),
     [yt("v1", "Luz", "Ola Lenta feat. Mar", duration=180)]),
    ("guest omitted", want("Luz", "Ola Lenta, Mar", duration=180), [yt("v1", "Luz", "Ola Lenta", duration=180.5)]),
    ("guest omitted far", want("Luz", "Ola Lenta, Mar", duration=180), [yt("v1", "Luz", "Ola Lenta", duration=183)]),
    ("guest omitted twice", want("Luz", "Ola Lenta, Mar", duration=180),
     [yt("v1", "Luz", "Ola Lenta", duration=180.5), yt("v2", "Luz", "Ola Lenta", duration=181)]),
    ("ampersand guests corroborated", want("Luz (feat. Ana & Bea)", "Ola Lenta", duration=180),
     [yt("v1", "Luz", "Ola Lenta, Ana, Bea", duration=180)]),
    ("ampersand band", want("Telón", "Trío Uno, Dos & Tres", duration=150),
     [yt("v1", "Telón", "Trío Uno, Dos & Tres", duration=150)]),
    ("spacing variant", want("Calle", "Ola Lenta, DJ Mar Azul", duration=200),
     [yt("v1", "Calle", "Ola Lenta, DJ MarAzul", duration=201)]),
    ("spacing short name", want("Calle", "Ola Lenta, D J", duration=200),
     [yt("v1", "Calle", "Ola Lenta, DJ", duration=200)]),
    ("conjoined credit", want("Calle", "Natos y Waor, Recycled J", duration=200),
     [yt("v1", "Calle", "Natos, Waor, Recycled J", duration=200)]),
    ("conjoined without anchor", want("Calle", "Natos y Waor", duration=200),
     [yt("v1", "Calle", "Natos, Waor", duration=200)]),
    ("garbled title", want("Inversión", "Ola Lenta", duration=200), [yt("v1", "Inversi—n", "Ola Lenta", duration=200.5)]),
    ("garbled short", want("Ñu", "Ola Lenta", duration=200), [yt("v1", "—u", "Ola Lenta", duration=200)]),
    ("isrc match", want("Brisa", "Faro Sur", duration=200, isrc="ESA011500001"),
     [yt("v1", "Brisa", "Faro Sur", duration=200, isrc="ESA011500001")]),
    ("isrc conflict", want("Brisa", "Faro Sur", duration=200, isrc="ESA011500001"),
     [yt("v1", "Brisa", "Faro Sur", duration=200, isrc="ESA011500002")]),
    ("isrc rescues credits", want("Brisa", "Faro Sur, Mar", duration=200, isrc="esa011500001"),
     [yt("v1", "Brisa", "Faro Sur", duration=200, isrc="ESA011500001")]),
    ("mbid conflict", want("Brisa", "Faro Sur", duration=200, mbid=MBID_A),
     [yt("v1", "Brisa", "Faro Sur", duration=200, mbid=MBID_B)]),
    ("unknown artist", want("Brisa", "Unknown", duration=200), [yt("v1", "Brisa", "Unknown", duration=200)]),
    ("sequel title", want("Demons", "Faro Sur", duration=200),
     [yt("v1", "Demons", "Faro Sur", duration=200), yt("v2", "Demons II", "Faro Sur", duration=200)]),
    ("near titles", want("Cuesta arriba", "Bruma Clara", duration=200),
     [yt("v1", "Cuesta abajo", "Bruma Clara", duration=200), yt("v2", "Cuesta arriba (Remix)", "Bruma Clara", duration=230)]),
    ("duplicate ids", want("Brisa", "Faro Sur", duration=200),
     [yt("v1", "Brisa x", "Faro Sur", duration=200), yt("v2", "Otra", "Otro", duration=10), yt("v1", "Brisa", "Faro Sur", duration=200)]),
    ("accents and case", want("CANCIÓN ÚNICA", "Lúa Norte", duration=200), [yt("v1", "Cancion unica", "LUA NORTE", duration=203)]),
    ("percent tolerance", want("Suite", "Orquesta", duration=600), [yt("v1", "Suite", "Orquesta", duration=611)]),
    ("remaster", want("Brisa - 2011 Remaster", "Faro Sur", duration=200), [yt("v1", "Brisa", "Faro Sur", duration=200)]),
    ("taylor version", want("Love Story (Taylor's Version)", "Taylor", duration=236),
     [yt("v1", "Love Story (Taylor's Version)", "Taylor", duration=236), yt("v2", "Love Story", "Taylor", duration=235)]),
    ("no candidates", want("Brisa", "Faro Sur", duration=200), []),
    ("empty title candidate", want("Brisa", "Faro Sur", duration=200), [yt("v1", "(feat. Mar)", "Faro Sur", duration=200)]),
    ("album bonus", want("Brisa", "Faro Sur", "Costa", 200),
     [yt("v1", "Brisa", "Faro Sur", "Costa", 200), yt("v2", "Brisa", "Faro Sur", "Directo", 200)]),
    ("featuring both sides", want("Ola (featuring Ana)", "Mar ft. Bea", duration=200),
     [yt("v1", "Ola", "Mar, Ana, Bea", duration=200)]),
    ("semicolon guests", want("Ola (feat. Ana; Bea)", "Mar", duration=200), [yt("v1", "Ola", "Mar, Ana, Bea", duration=200)]),
]


def scored(entry):
    keep = {k: entry[k] for k in ("score", "reasons", "title_exact", "credits", "close_duration",
                                  "artist_spacing", "artist_conjunction", "title_garbled")}
    keep["source_id"] = entry["track"]["source_id"]
    keep["evidence"] = entry.get("evidence")
    return keep


def main():
    out = {"cases": [], "ratios": []}
    for name, wanted, candidates in CASES:
        ranked = matcher.rank(wanted, [Track(**c) for c in candidates])
        out["cases"].append({
            "name": name, "wanted": wanted, "candidates": candidates,
            "ranked": [scored(c) for c in ranked["candidates"]],
            "selected": ranked["selected"]["source_id"] if ranked["selected"] else None,
            "choiceReason": ranked["choiceReason"],
        })
    rng = random.Random(85)
    for length in (0, 1, 5, 30, 199, 200, 260, 450):
        for alphabet in ("ab", "abcde ", "aaaaaaaaab"):
            a = "".join(rng.choice(alphabet) for _ in range(length))
            b = "".join(rng.choice(alphabet) for _ in range(length + rng.randint(0, 40)))
            out["ratios"].append({"a": a, "b": b, "ratio": SequenceMatcher(None, a, b).ratio()})
    path = Path(__file__).with_name("matching_cases.json")
    path.write_text(json.dumps(out, ensure_ascii=False, indent=1) + "\n")
    print(f"{len(out['cases'])} cases, {len(out['ratios'])} ratios -> {path.name}")


if __name__ == "__main__":
    main()

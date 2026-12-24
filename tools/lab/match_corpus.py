"""Collects the metadata corpus of the matching study (#93): which recording is which, according to MusicBrainz.

The truth does not come from Requiem: it is the recording id that MusicBrainz editors gave to each track of each
release. A case takes one recording as one release describes it (what an import asks for) and, as candidates, the same
recording as another release describes it plus other recordings with the same title: live takes, remixes, edits, clean
and explicit versions, homonyms. Every case is asked again without its right candidate.

Artists were chosen before looking at any result, for having many versions of the same songs, and go alternately to
calibration and evaluation. Only MusicBrainz ids and artist names are sent, with a generic User-Agent; answers are kept
under `runtime/match-study` and the corpus holds core data only (CC0).

    .venv/bin/python tools/lab/match_corpus.py            # downloads what is missing, then writes the corpus
    .venv/bin/python tools/lab/match_corpus.py --offline  # writes it again from the answers kept
"""

import json
import random
import re
import sys
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / "runtime/match-study/musicbrainz"
OUT = ROOT / "tests/matching/corpus.json"
USER_AGENT = "match-study/0.1"
GAP_S = 1.1  # MusicBrainz asks for one request per second
SEED = 93
HARD, EASY = 20, 6  # recordings per artist with and without a namesake
ARTISTS = ("Nirvana", "Daft Punk", "Queen", "Eminem", "Dua Lipa", "Depeche Mode", "Shakira", "Björk", "Radiohead",
           "Metallica", "Héroes del Silencio", "Rosalía", "Estopa", "Manu Chao", "Gorillaz", "Extremoduro")
KINDS = ("album", "single", "live", "compilation")
VERSIONS = {
    "live": r"\b(live|en vivo|en directo|unplugged|concert)\b", "remix": r"\b(re)?mixx?\b|\b(rmx|dub|rework)\b",
    "clean": r"\b(clean|censored|radio edit)\b", "explicit": r"\bexplicit\b", "edit": r"\b(edit|short|extended)\b",
    "remaster": r"\bremaster(ed|izado)?\b", "acoustic": r"\b(acoustic|acustic[oa])\b", "demo": r"\b(demo|rehearsal|outtake)\b",
    "instrumental": r"\b(instrumental|karaoke|a ?capp?ell?a)\b",
}


def get(url, path, offline):
    """The answer kept in `path`, asked for once. A 5xx means wait, not that there is nothing."""
    if path.exists():
        return json.loads(path.read_text())
    if offline:
        return None
    for attempt in range(8):
        time.sleep(GAP_S if attempt == 0 else min(30, 3 * attempt))
        try:
            request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, "Accept": "application/json"})
            with urllib.request.urlopen(request, timeout=40) as response:
                body = json.loads(response.read())
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(body))
            return body
        except urllib.error.HTTPError as exc:
            if exc.code != 429 and exc.code < 500:
                raise
        except (OSError, ValueError):
            pass
    print("no answer:", path.name, file=sys.stderr)
    return None


def slug(text):
    return re.sub(r"[^a-z0-9]+", "-", unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode().lower())


def base(title):
    """The song without its version: "Lithium (live at Reading)" and "Lithium - Remastered" are "lithium"."""
    plain = re.sub(r"[(\[].*?[)\]]", " ", title)
    plain = re.sub(r"\s-\s.*", " ", plain)
    return slug(plain).strip("-")


def musicbrainz(name, offline):
    query = urllib.parse.urlencode({"query": f'artist:"{name}"', "fmt": "json", "limit": 5})
    found = get(f"https://musicbrainz.org/ws/2/artist?{query}", CACHE / f"{slug(name)}.json", offline) or {}
    exact = [a for a in found.get("artists", []) if a["name"].casefold() == name.casefold()]
    if not exact:
        return None, []
    pages = []
    for kind in KINDS:
        query = urllib.parse.urlencode({"artist": exact[0]["id"], "type": kind, "status": "official", "limit": 100,
                                        "inc": "recordings+artist-credits+isrcs", "fmt": "json"}, safe="+")
        page = get(f"https://musicbrainz.org/ws/2/release?{query}", CACHE / f"{slug(name)}-{kind}.json", offline)
        pages += page["releases"] if page else []
    return exact[0]["id"], pages


def tracks(name, releases):
    """Each track as its release prints it, with the recording MusicBrainz says it is."""
    out, seen = [], set()
    for release in releases:
        for medium in release.get("media", []):
            for track in medium.get("tracks", []):
                recording = track["recording"]
                length = track.get("length") or recording.get("length")
                credits = track.get("artist-credit") or recording.get("artist-credit") or []
                if recording.get("video") or not length or not credits:
                    continue
                key = (recording["id"], track["title"], release["title"], length)
                if key in seen:
                    continue
                seen.add(key)
                out.append({"recording": recording["id"], "title": track["title"], "album": release["title"],
                            "names": [c["name"] for c in credits],
                            "credit": "".join(c["name"] + c.get("joinphrase", "") for c in credits),
                            "ms": length, "isrcs": sorted(recording.get("isrcs", [])), "by": name,
                            "note": recording.get("disambiguation", "")})
    return out


def versions(track):
    text = unicodedata.normalize("NFKD", f"{track['title']} {track['album']} {track['note']}").encode("ascii", "ignore").decode()
    return sorted(k for k, pattern in VERSIONS.items() if re.search(pattern, text, re.I))


def cases(pools):
    rng = random.Random(SEED)
    namesakes = defaultdict(dict)  # base title → recording → its tracks, of every artist
    for pool in pools.values():
        for track in pool:
            namesakes[base(track["title"])].setdefault(track["recording"], []).append(track)
    chosen, population = [], {}
    for name, pool in pools.items():
        recordings = defaultdict(list)
        for track in pool:
            recordings[track["recording"]].append(track)
        hard, easy = [], []
        for ident, described in sorted(recordings.items()):
            albums = {t["album"] for t in described}
            key = base(described[0]["title"])
            if len(albums) < 2 or not key:
                continue
            (hard if len(namesakes[key]) > 1 else easy).append(ident)
        population[name] = {"recordings": len(recordings), "inTwoReleases": len(hard) + len(easy), "withNamesake": len(hard)}
        for group, size in ((hard, HARD), (easy, EASY)):
            for ident in rng.sample(group, min(size, len(group))):
                described = sorted(recordings[ident], key=lambda t: (t["album"], t["title"], t["ms"]))
                wanted = rng.choice(described)
                right = rng.choice([t for t in described if t["album"] != wanted["album"]])
                others = [rng.choice(rows) for other, rows in sorted(namesakes[base(wanted["title"])].items()) if other != ident]
                # The nearest in length are the ones that can be mistaken for it.
                others.sort(key=lambda t: abs(t["ms"] - wanted["ms"]))
                chosen.append((name, wanted, right, others[:4]))
    return chosen, population


def acoustids(idents, offline):
    out = {}
    for i in range(0, len(idents), 40):
        part = idents[i:i + 40]
        query = urllib.parse.urlencode([("format", "json"), ("batch", "1")] + [("mbid", m) for m in part])
        body = get(f"https://api.acoustid.org/v2/track/list_by_mbid?{query}", CACHE / f"acoustid-{SEED}-{slug(part[0])}.json", offline)
        for row in (body or {}).get("mbids", []):
            out[row["mbid"]] = sorted(t["id"][:8] for t in row["tracks"])
    return out


def main():
    offline = "--offline" in sys.argv
    pools, ids = {}, {}
    for name in ARTISTS:
        ident, releases = musicbrainz(name, offline)
        pool = tracks(name, releases)
        print(f"{name}: {len(releases)} releases, {len(pool)} tracks", file=sys.stderr)
        if pool:
            ids[name], pools[name] = ident, pool
    chosen, population = cases(pools)
    table, index = [], {}

    def row(track):
        key = (track["recording"], track["title"], track["album"], track["ms"])
        if key not in index:
            index[key] = len(table)
            table.append([track["recording"], track["title"], track["names"], track["credit"], track["album"], track["ms"],
                          track["isrcs"], versions(track), track["note"]])
        return index[key]

    listed = [{"artist": name, "wanted": row(wanted), "right": row(right), "others": [row(o) for o in others]}
              for name, wanted, right, others in chosen]
    prints = acoustids(sorted({r[0] for r in table}), offline)
    names = list(pools)
    corpus = {
        "source": "MusicBrainz core data, CC0 1.0 (https://musicbrainz.org/doc/About/Data_License)",
        "collected": time.strftime("%Y-%m-%d", time.gmtime()), "seed": SEED,
        "artists": {n: {"mbid": ids[n], "set": "calibration" if i % 2 == 0 else "evaluation", **population[n]}
                    for i, n in enumerate(names)},
        "columns": ["recording", "title", "names", "credit", "album", "ms", "isrcs", "versions", "note"],
        "tracks": table, "cases": listed, "acoustids": prints}
    head = {k: v for k, v in corpus.items() if k not in ("tracks", "cases", "acoustids")}
    lines = json.dumps(head, ensure_ascii=False, indent=1)[:-2]
    for key in ("tracks", "cases"):
        lines += f',\n "{key}": [\n' + ",\n".join(json.dumps(r, ensure_ascii=False, separators=(",", ":")) for r in corpus[key]) + "\n ]"
    lines += ',\n "acoustids": {\n' + ",\n".join(f"{json.dumps(k)}:{json.dumps(v, separators=(',', ':'))}" for k, v in sorted(prints.items())) + "\n }\n}\n"
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(lines)
    assert json.loads(lines) == corpus
    print(f"{len(listed)} cases, {len(table)} tracks, {OUT.stat().st_size // 1024} KiB; "
          f"AcoustID knows {sum(1 for v in prints.values() if v)} of {len({r[0] for r in table})} recordings; "
          f"versions {dict(Counter(v for r in table for v in r[7]))}", file=sys.stderr)


if __name__ == "__main__":
    main()

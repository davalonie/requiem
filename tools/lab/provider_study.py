"""Second half of the #86 provider study: what the free providers cannot say by themselves.

Reads the report of `cargo run -p requiem-providers --example provider_study` and measures, per seed:

- identity: which exact-name MusicBrainz candidate shares song titles with the artist's YouTube Music page
  (a stand-in for the local library); whether "best score" picked the same one;
- coverage, stability and novelty of LB Radio, like the #54 sample;
- affinity of every proposed artist: shared tags, ListenBrainz similarity, YouTube Music related artists;
- reproducible availability of a fixed sample of candidates on YouTube Music (what the helper can play);
- release-calendar gaps against YouTube Music, covers and licensed photos;
- requests, errors and latency per provider, and requests per playable candidate.

Only artist names and track titles go to YouTube Music, without an account.

    .venv/bin/python tools/lab/provider_study.py runtime/provider-study/rust-<date>.json runtime/provider-study/report-<date>
"""

import hashlib
import json
import re
import statistics
import sys
import time
import unicodedata
from collections import Counter, defaultdict
from pathlib import Path

SAMPLE_PER_SEED = 20
HIP_HOP = {"hip hop", "hiphop", "rap", "trap", "spanish hip hop", "hip hop español", "rap español", "urbano latino",
           "reggaeton", "latin trap", "conscious hip hop", "boom bap", "gangsta rap", "drill", "r&b", "latin urban"}


def norm(text):
    text = unicodedata.normalize("NFKD", text or "").encode("ascii", "ignore").decode().casefold()
    return re.sub(r"[^a-z0-9]", "", text)


def base_title(title):
    """The title without (feat. …), [Remix] or ' - Live' parts."""
    return norm(re.split(r"\s[-–]\s", re.sub(r"[(\[].*?[)\]]", "", title or ""))[0])


def answer(value, kind):
    return value["value"] if isinstance(value, dict) and value.get("type") == kind else None


def pct(part, whole):
    return round(100 * part / whole, 1) if whole else None


def p(values, q):
    values = sorted(values)
    return values[min(len(values) - 1, int(q * len(values)))] if values else None


class YouTubeMusic:
    def __init__(self):
        from ytmusicapi import YTMusic
        # Like 0.X: with language="es" the "songs" filter returns nothing (ytmusicapi 1.12.3, measured 21-12-2026).
        self.api = YTMusic()
        self.calls = []

    def _call(self, kind, fn, *args, **kwargs):
        started = time.monotonic()
        try:
            result, ok = fn(*args, **kwargs), True
        except Exception as error:  # noqa: BLE001 - every failure is a measured outcome
            result, ok = error, False
        self.calls.append({"kind": kind, "ok": ok, "ms": round(1000 * (time.monotonic() - started))})
        time.sleep(0.3)
        return result if ok else None

    def artist(self, name):
        found = self._call("searchArtist", self.api.search, name, filter="artists", limit=5) or []
        exact = [a for a in found if norm(a.get("artist") or a.get("title")) == norm(name) and a.get("browseId")]
        if not exact:
            return None
        page = self._call("artist", self.api.get_artist, exact[0]["browseId"]) or {}
        section = lambda key: (page.get(key) or {}).get("results") or []  # noqa: E731
        return {
            "browseId": exact[0]["browseId"],
            "homonymsListed": len(exact),
            "songs": [s.get("title") for s in section("songs")],
            "related": [r.get("title") for r in section("related")],
            "releases": [{"title": a.get("title"), "year": a.get("year"), "kind": kind}
                         for kind in ("albums", "singles") for a in section(kind)],
        }

    def playable(self, title, artists, length_ms):
        found = self._call("searchSong", self.api.search, f"{title} {artists[0]}", filter="songs", limit=5)
        if found is None:
            return {"result": "error"}
        wanted = {norm(a) for a in artists}
        for song in found:
            names = {norm(a.get("name")) for a in song.get("artists") or []}
            if base_title(song.get("title")) != base_title(title) or not names & wanted:
                continue
            seconds = song.get("duration_seconds")
            if length_ms and seconds and abs(seconds - length_ms / 1000) > 15:
                return {"result": "differentLength", "videoId": song.get("videoId")}
            return {"result": "playable", "videoId": song.get("videoId")}
        return {"result": "notFound"}


def identity(seed, yt_artist):
    exact = seed["identity"].get("exact", [])
    songs = {base_title(s) for s in (yt_artist or {}).get("songs", [])} - {""}
    rows = []
    for item in exact:
        titles = (answer(item.get("recordings"), "recordingTitles") or {}).get("titles", [])
        overlap = len(songs & {base_title(t) for t in titles})
        c = item["candidate"]
        rows.append({"mbid": c["mbid"], "score": c["score"], "country": c.get("country"),
                     "disambiguation": c.get("disambiguation"), "recordings": len(titles), "sharedTitles": overlap})
    chosen = seed["identity"].get("chosen", {}).get("mbid")
    best = max(rows, key=lambda r: r["sharedTitles"], default=None)
    verdict = ("noLibraryEvidence" if not best or best["sharedTitles"] == 0
               else "confirmed" if best["mbid"] == chosen else "wrongArtist")
    return {"exactMatches": len(exact), "candidates": rows, "chosen": chosen, "verdict": verdict,
            "libraryProxySongs": len(songs)}


def radio(seed):
    seed_id = seed["identity"]["chosen"]["mbid"]
    runs = []
    for run in seed["radio"]:
        recs = [r for r in run["recordings"] if r["artist"] != seed_id]
        runs.append({"run": run["run"], "mode": run["mode"], "outcome": run["outcome"]["result"],
                     "otherArtists": len({r["artist"] for r in recs}), "recordings": len({r["recording"] for r in recs}),
                     "medianListens": statistics.median([r["listens"] for r in recs]) if recs else None,
                     "ids": {r["recording"] for r in recs}, "artists": {r["artist"] for r in recs}})
    medium = [r for r in runs if r["mode"] == "medium"]
    jaccard = lambda a, b: round(len(a & b) / len(a | b), 2) if a | b else None  # noqa: E731
    stability = [jaccard(medium[i]["ids"], medium[j]["ids"]) for i in range(len(medium)) for j in range(i + 1, len(medium))]
    artists_stable = [jaccard(medium[i]["artists"], medium[j]["artists"]) for i in range(len(medium)) for j in range(i + 1, len(medium))]
    for r in runs:
        r.pop("ids"), r.pop("artists")
    return runs, stability, artists_stable


def affinity(seed, yt_artist):
    seed_id = seed["identity"]["chosen"]["mbid"]
    details = answer(seed["identity"]["exact"][0].get("details"), "artistDetails") or {}
    seed_tags = {t.casefold() for t in details.get("genres", []) + details.get("tags", [])}
    recordings = {r["mbid"]: r for r in seed["recordings"]}
    similar = {norm(s["name"]): s for s in answer(seed.get("similar"), "similar") or []}
    similar_ids = {s["mbid"] for s in answer(seed.get("similar"), "similar") or []}
    related = {norm(n) for n in (yt_artist or {}).get("related", [])}
    artists = {}
    for run in seed["radio"]:
        for r in run["recordings"]:
            if r["artist"] == seed_id:
                continue
            a = artists.setdefault(r["artist"], {"name": r["artistName"], "tags": set(), "areas": set(), "recordings": 0})
            a["recordings"] += 1
            info = recordings.get(r["recording"])
            if info:
                a["tags"] |= {t.casefold() for t in info.get("artistTags", [])}
                a["areas"] |= {x["area"] for x in info.get("artists", []) if x["mbid"] == r["artist"] and x.get("area")}
    rows = []
    for mbid, a in artists.items():
        signals = []
        if a["tags"] & seed_tags:
            signals.append("sharedTag")
        if a["tags"] & HIP_HOP and seed_tags & HIP_HOP:
            signals.append("sameFamily")
        if mbid in similar_ids or norm(a["name"]) in similar:
            signals.append("listenBrainzSimilar")
        if norm(a["name"]) in related:
            signals.append("youtubeRelated")
        rows.append({"artist": a["name"], "areas": sorted(a["areas"]), "tags": sorted(a["tags"])[:6],
                     "signals": signals, "recordings": a["recordings"]})
    rows.sort(key=lambda r: (len(r["signals"]), r["artist"]))
    independent = [r for r in rows if {"listenBrainzSimilar", "youtubeRelated"} & set(r["signals"])]
    return {
        "seedTags": sorted(seed_tags),
        "artists": len(rows),
        "withAnySignal": pct(sum(bool(r["signals"]) for r in rows), len(rows)),
        "inYouTubeRelated": pct(sum("youtubeRelated" in r["signals"] for r in rows), len(rows)),
        "inListenBrainzSimilar": pct(sum("listenBrainzSimilar" in r["signals"] for r in rows), len(rows)),
        "novelBeyondBothLists": pct(len(rows) - len(independent), len(rows)),
        "noSignal": [r["artist"] for r in rows if not r["signals"]],
        "areas": Counter(area for r in rows for area in r["areas"]).most_common(6),
        "rows": rows,
    }


def sample(seed):
    seed_id = seed["identity"]["chosen"]["mbid"]
    first = next((r for r in seed["radio"] if r["run"] == 1), None)
    ids = sorted({r["recording"] for r in (first or {}).get("recordings", []) if r["artist"] != seed_id},
                 key=lambda m: hashlib.sha1(m.encode()).hexdigest())
    known = {r["mbid"]: r for r in seed["recordings"]}
    return [known[m] for m in ids if m in known][:SAMPLE_PER_SEED], len(ids)


def calendar(seed, yt_artist):
    if (seed.get("releaseGroupsOutcome") or {}).get("result") not in ("found", "empty"):
        return {"unavailable": seed.get("releaseGroupsOutcome")}
    groups = (answer(seed.get("releaseGroups"), "releaseGroups") or {})
    items = groups.get("items", [])
    mb_titles = {base_title(g["title"]) for g in items}
    years = [g["firstReleaseDate"][:4] for g in items if g.get("firstReleaseDate")]
    yt = [r for r in (yt_artist or {}).get("releases", []) if r.get("title")]
    recent = [r for r in yt if (r.get("year") or "") >= "2025"]
    missing = [r["title"] for r in recent if base_title(r["title"]) not in mb_titles]
    covers = seed.get("covers", [])
    return {"releaseGroups": len(items), "total": groups.get("total"), "latestYear": max(years) if years else None,
            "youtubeLatestYear": max((r.get("year") or "" for r in yt), default=None) or None,
            "youtubeRecent": len(recent), "recentMissingInMusicBrainz": missing,
            "latestWithCover": f"{sum(1 for c in covers if c.get('cover'))}/{len(covers)}"}


def images(seed):
    entries = list(seed.get("images", {}).values())
    with_qid = [e for e in entries if e.get("wikidata")]
    with_file = [e for e in with_qid if e.get("file")]
    licensed = [answer(e.get("image"), "image") for e in with_file]
    licensed = [i for i in licensed if i]
    return {"artists": len(entries), "wikidata": len(with_qid), "photo": len(with_file),
            "reusable": sum(1 for i in licensed if i.get("reusable")),
            "licences": Counter(i.get("license") for i in licensed).most_common()}


def provider_calls(calls):
    by = defaultdict(list)
    for c in calls:
        by[c["provider"]].append(c)
    out = {}
    for provider, rows in sorted(by.items()):
        ms = [r["ms"] for r in rows]
        statuses = Counter(str(r["status"]) for r in rows)
        out[provider] = {"requests": len(rows), "statuses": dict(statuses), "p50ms": p(ms, 0.5), "p95ms": p(ms, 0.95),
                         "maxMs": max(ms)}
    return out


def main():
    source, target = Path(sys.argv[1]), Path(sys.argv[2])
    data = json.loads(source.read_text())
    yt = YouTubeMusic()
    seeds = []
    for seed in data["seeds"]:
        print("·", seed["name"], file=sys.stderr)
        row = {"name": seed["name"], "group": seed["group"]}
        if not seed["identity"].get("chosen"):
            found = seed["identity"]["search"].get("result") in ("found", "empty")
            row["identity"] = {"verdict": "notInMusicBrainz" if found else "providerUnavailable", "exactMatches": 0,
                               "search": seed["identity"]["search"]}
            seeds.append(row)
            continue
        yt_artist = yt.artist(seed["name"])
        row["identity"] = identity(seed, yt_artist)
        row["radio"], row["stability"], row["artistStability"] = radio(seed)
        row["affinity"] = affinity(seed, yt_artist)
        picked, pool = sample(seed)
        checks = []
        for rec in picked:
            names = [a["name"] for a in rec["artists"]] or [rec["credit"]]
            checks.append({"title": rec["title"], "artist": rec["credit"], **yt.playable(rec["title"], names, rec.get("lengthMs"))})
        outcomes = Counter(c["result"] for c in checks)
        row["availability"] = {"pool": pool, "sampled": len(checks), "outcomes": dict(outcomes),
                               "playable": pct(outcomes["playable"], len(checks)), "checks": checks}
        row["calendar"] = calendar(seed, yt_artist)
        row["images"] = images(seed)
        recs = seed["recordings"]
        row["recordingDetails"] = {"asked": len({r["recording"] for run in seed["radio"] for r in run["recordings"]}),
                                   "known": len(recs), "withLength": sum(1 for r in recs if r.get("lengthMs")),
                                   "withCover": sum(1 for r in recs if r.get("hasCover"))}
        seeds.append(row)
    report = {"source": source.name, "providers": provider_calls(data["calls"]), "rustElapsedMs": data["elapsedMs"],
              "youtubeMusic": {"requests": len(yt.calls), "errors": sum(not c["ok"] for c in yt.calls),
                               "p50ms": p([c["ms"] for c in yt.calls], 0.5), "p95ms": p([c["ms"] for c in yt.calls], 0.95)},
              "seeds": seeds}
    target.with_suffix(".json").write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(f"→ {target.with_suffix('.json')}", file=sys.stderr)


if __name__ == "__main__":
    main()

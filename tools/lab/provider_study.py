"""Second half of the #86 provider study: what the free providers cannot say by themselves.

Reads the report of `cargo run -p requiem-providers --example provider_study` and measures, per seed:

- identity: which exact-name MusicBrainz candidate shares song titles with the artist's YouTube Music page
  (a stand-in for the local library); whether "best score" picked the same one;
- coverage, stability and novelty of LB Radio, like the #54 sample;
- affinity of every proposed artist: shared tags, ListenBrainz similarity, YouTube Music related artists;
- for a fixed sample of candidates, three separate levels: a YouTube Music song whose metadata matches
  (same base title and version, a credited artist, length within 15 s); that song available on the service
  (a videoId, not disabled, playability OK for audio); and playback verified (yt-dlp, as the helper does,
  resolves an audio format and its server returns the first kilobyte);
- release-calendar gaps against YouTube Music, covers and licensed photos;
- requests, errors and latency per provider, and requests per playable candidate.

Only artist names, track titles and video ids go to YouTube Music, without an account.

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


def _parts(title):
    """(main title, extra parts): bracketed texts and ' - ' suffixes."""
    title = title or ""
    extra = re.findall(r"[(\[]([^)\]]*)[)\]]", title)
    rest = re.sub(r"[(\[][^)\]]*[)\]]", " ", title)
    pieces = re.split(r"\s[-–—]\s", rest)
    return pieces[0], extra + pieces[1:]


def base_title(title):
    """The title without (feat. …), [Remix] or ' - Live' parts."""
    return norm(_parts(title)[0])


def _plain(text):
    return " ".join(re.sub(r"[^a-z0-9]+", " ", unicodedata.normalize("NFKD", text or "").encode("ascii", "ignore")
                           .decode().casefold()).split())


_CREDIT = re.compile(r"^(feat|ft|featuring|with|con|prod|produced by)\b")
# A different recording of the same song. Remixes and mixes keep the remixer's name: two remixes differ.
_KINDS = [
    ("remix", re.compile(r"\b(remix|rmx|mix|bootleg|rework|flip)\b"), True),
    ("live", re.compile(r"\b(live|en directo|directo|en vivo|live session|tiny desk)\b"), False),
    ("acoustic", re.compile(r"\b(acoustic|acustico|acustica|unplugged|stripped)\b"), False),
    ("instrumental", re.compile(r"\b(instrumental|karaoke)\b"), False),
    ("tempo", re.compile(r"\b(sped up|speed up|slowed|reverb|nightcore)\b"), True),
    ("demo", re.compile(r"\b(demo|maqueta)\b"), False),
    ("edit", re.compile(r"\b(radio edit|edit|extended|clean|explicit version)\b"), True),
]


def version(title):
    """The set of version marks of a title: frozenset() for the original recording."""
    marks = set()
    for part in _parts(title)[1]:
        text = _plain(part)
        if not text or _CREDIT.match(text):
            continue
        # Remaster notes and unknown parts (a film, a credit without "feat") are the same recording.
        for kind, pattern, keep_text in _KINDS:
            if pattern.search(text):
                marks.add(f"{kind}:{norm(pattern.sub('', text))}" if keep_text else kind)
                break
    return frozenset(marks)


# Outcomes of matching one recording against a list of search results, best first.
LEVELS = ["metadataMatch", "unavailableOnService", "differentLength", "versionMismatch", "notFound"]


def classify(results, title, artists, length_ms):
    """The best outcome over every result, and the song behind it. A partial match never hides a later full one."""
    wanted = {norm(a) for a in artists} - {""}
    best = ("notFound", None)
    for song in results or []:
        names = {norm(a.get("name")) for a in song.get("artists") or []}
        if base_title(song.get("title")) != base_title(title) or not names & wanted:
            continue
        if version(song.get("title")) != version(title):
            level = "versionMismatch"
        elif length_ms and song.get("duration_seconds") and abs(song["duration_seconds"] - length_ms / 1000) > 15:
            level = "differentLength"
        elif not song.get("videoId") or song.get("isAvailable") is False:
            level = "unavailableOnService"
        else:
            return "metadataMatch", song
        if LEVELS.index(level) < LEVELS.index(best[0]):
            best = (level, song)
    return best


def service_playable(song_page):
    """(available, reason) from ytmusicapi's get_song: playability OK and audio-only allowed."""
    status = (song_page or {}).get("playabilityStatus") or {}
    if status.get("status") != "OK":
        return False, status.get("status") or "noAnswer"
    audio = ((status.get("audioOnlyPlayability") or {}).get("audioOnlyPlayabilityRenderer") or {}).get("audioOnlyAvailability")
    if audio and audio != "FEATURE_AVAILABILITY_ALLOWED":
        return False, audio
    return True, None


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

    def check(self, title, artists, length_ms, fetch_audio):
        """Metadata match, then availability on the service, then playback verified with `fetch_audio`."""
        found = self._call("searchSong", self.api.search, f"{title} {artists[0]}", filter="songs", limit=10)
        if found is None:
            return {"level": "searchError", "metadata": False, "available": False, "verified": False}
        level, song = classify(found, title, artists, length_ms)
        out = {"level": level, "metadata": level == "metadataMatch", "available": False, "verified": False,
               "videoId": (song or {}).get("videoId"), "found": (song or {}).get("title")}
        if level != "metadataMatch":
            return out
        out["available"], out["reason"] = service_playable(self._call("song", self.api.get_song, song["videoId"]))
        if not out["available"]:
            out["level"] = "notPlayableOnService"
            return out
        out["verified"], out["reason"] = fetch_audio(song["videoId"])
        out["level"] = "playbackVerified" if out["verified"] else "playbackFailed"
        return out


def fetch_audio(video_id):
    """What the helper does: yt-dlp resolves an audio format; its server must return the first kilobyte."""
    import urllib.request

    import yt_dlp
    options = {"quiet": True, "no_warnings": True, "noconfig": True, "skip_download": True,
               "format": "bestaudio[ext=m4a]/bestaudio", "noplaylist": True}
    try:
        with yt_dlp.YoutubeDL(options) as ydl:
            info = ydl.extract_info(f"https://music.youtube.com/watch?v={video_id}", download=False)
        request = urllib.request.Request(info["url"], headers={**(info.get("http_headers") or {}), "Range": "bytes=0-1023"})
        with urllib.request.urlopen(request, timeout=20) as response:
            ok = response.status in (200, 206) and len(response.read()) > 0
        return ok, None if ok else f"status {response.status}"
    except Exception as error:  # noqa: BLE001 - the failure kind is the measurement
        return False, type(error).__name__
    finally:
        time.sleep(0.5)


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
    return {"exactMatches": len(exact), "candidates": rows, "chosen": chosen,
            "verdict": identity_verdict(rows, chosen), "libraryProxySongs": len(songs),
            "proxyHomonyms": (yt_artist or {}).get("homonymsListed", 0)}


def identity_verdict(rows, chosen):
    """confirmed only when the chosen artist alone shares the most titles with the library proxy."""
    ranked = sorted(rows, key=lambda r: r["sharedTitles"], reverse=True)
    if not ranked or ranked[0]["sharedTitles"] == 0:
        return "noLibraryEvidence"
    if len(ranked) > 1 and ranked[1]["sharedTitles"] == ranked[0]["sharedTitles"]:
        return "tied"
    return "confirmed" if ranked[0]["mbid"] == chosen else "wrongArtist"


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


def photo_coverage(seeds):
    """Photos per unique artist across every seed: an artist proposed for several seeds counts once."""
    unique = {}
    for seed in seeds:
        for mbid, entry in (seed.get("images") or {}).items():
            unique.setdefault(mbid, entry)
    entries = list(unique.values())
    licensed = [answer(e.get("image"), "image") for e in entries if e.get("file")]
    licensed = [i for i in licensed if i]
    return {"uniqueArtists": len(entries), "wikidata": sum(1 for e in entries if e.get("wikidata")),
            "photo": sum(1 for e in entries if e.get("file")),
            "reusable": sum(1 for i in licensed if i.get("reusable")),
            "licences": Counter(i.get("license") for i in licensed).most_common()}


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
            checks.append({"title": rec["title"], "artist": rec["credit"],
                           **yt.check(rec["title"], names, rec.get("lengthMs"), fetch_audio)})
        row["availability"] = {"pool": pool, "sampled": len(checks),
                               "levels": dict(Counter(c["level"] for c in checks)),
                               "metadataMatch": sum(c["metadata"] for c in checks),
                               "availableOnService": sum(c["available"] for c in checks),
                               "playbackVerified": sum(c["verified"] for c in checks), "checks": checks}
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
              "photos": photo_coverage(data["seeds"]), "seeds": seeds}
    target.with_suffix(".json").write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(f"→ {target.with_suffix('.json')}", file=sys.stderr)


if __name__ == "__main__":
    main()

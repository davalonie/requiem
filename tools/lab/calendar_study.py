"""Release-calendar study for #86 and #89: can the iTunes Search API replace Deezer as the calendar source?

Sources, per seed artist of the provider study:
- MusicBrainz release groups, from the report of `cargo run -p requiem-providers --example provider_study`;
- iTunes Search API, `search` (entity=musicArtist) and `lookup` (entity=album, limit=200), country ES, no key,
  one call every ITUNES_GAP_S seconds (Apple asks for about 20 per minute);
- Deezer `search/artist` and `artist/{id}/albums`, the route of the 0.X calendar, while it still answers;
- YouTube Music through ytmusicapi: albums and singles of the artist page with their year, and the publish date of
  each recent release's first track.

Only metadata is studied: names, dates, kinds and track counts. Artwork, preview and store URLs are dropped when a
response is read and never stored, because Apple's terms govern them apart ("Promo Content") and their use needs its
own authorisation. Only artist names and catalogue ids are sent, with a generic User-Agent and no account.

A release is identified by its base title (no "- Single", "(feat. …)"). With no source as ground truth, each one is
measured against the union of releases dated from WINDOW_START on, and against the 47 entries the provider study found
in YouTube Music but not in MusicBrainz.

    .venv/bin/python tools/lab/calendar_study.py runtime/provider-study/rust-<date>.json \
        runtime/provider-study/report-<date>.json runtime/provider-study/calendar-<date>
    .venv/bin/python tools/lab/calendar_study.py --future runtime/provider-study/calendar-future-<date>
"""

import json
import re
import sys
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
from collections import Counter
from datetime import date, datetime
from pathlib import Path
from zoneinfo import ZoneInfo

from provider_study import answer, base_title, norm, p, pct

WINDOW_START = "2025-01-01"
TODAY = date.today().isoformat()
USER_AGENT = "provider-study/0.1"
MADRID = ZoneInfo("Europe/Madrid")
ITUNES_GAP_S = 3.2  # "approximately 20 calls per minute"
ITUNES_LIMIT = 200  # documented maximum; there is no offset
DEEZER_GAP_S = 0.25
REISSUE = re.compile(r"\b(remaster(ed)?|deluxe|anniversary|aniversario|expanded|edition|edicion|reissue|reedicion)\b")
MEDIA_FIELDS = ("artwork", "preview", "cover", "picture", "url", "link", "share")


def words(text):
    """Lower-case ASCII words: "Nevermind (Remastered)" → "nevermind remastered"."""
    text = unicodedata.normalize("NFKD", text or "").encode("ascii", "ignore").decode().casefold()
    return " ".join(re.findall(r"[a-z0-9]+", text))


def release_key(title):
    return base_title(title)


def madrid_day(timestamp):
    """YouTube publishes releases at local midnight in Pacific time: 2026-12-10T15:00-08:00 is the 11th in Spain."""
    try:
        return datetime.fromisoformat(timestamp).astimezone(MADRID).date().isoformat()
    except (TypeError, ValueError):
        return None


def precision(day):
    return {10: "day", 7: "month", 4: "year"}.get(len(day or ""), None)


def metadata_only(record):
    """The record without artwork, previews or store links: those are media, governed by their own terms."""
    return {k: v for k, v in record.items() if not any(m in k.lower() for m in MEDIA_FIELDS)}


def store_kind(title):
    """iTunes names single and EP collections "X - Single" and "X - EP"."""
    match = re.search(r" - (Single|EP)$", title or "")
    return match.group(1).lower() if match else "album"


def copyright_holder(text):
    """"℗ 2026 Hijos de la Ruina" → "hijos de la ruina": who released the record, to tell homonyms apart."""
    holder = re.sub(r"^\s*(?:℗|\(P\)|©)?\s*\d{4}\s*", "", text or "")
    return words(holder) or None


def copyright_year(text):
    match = re.search(r"(?:℗|\(P\)|©)\s*(\d{4})", text or "")
    return match.group(1) if match else None


class Calls:
    def __init__(self):
        self.log = []
        self.last = {}

    def get(self, source, url, gap):
        wait = gap - (time.monotonic() - self.last.get(source, 0.0))
        if wait > 0:
            time.sleep(wait)
        self.last[source] = time.monotonic()
        started = time.monotonic()
        entry = {"source": source, "status": None, "cache": None}
        try:
            request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
            with urllib.request.urlopen(request, timeout=20) as response:
                entry.update(status=response.status, cache=response.headers.get("Cache-Control"))
                return json.load(response)
        except urllib.error.HTTPError as error:
            entry["status"] = error.code
            return None
        except (OSError, ValueError) as error:
            entry["status"] = type(error).__name__
            return None
        finally:
            entry["ms"] = round(1000 * (time.monotonic() - started))
            self.log.append(entry)

    def timed(self, source, fn, *args, **kwargs):
        started = time.monotonic()
        try:
            result, status = fn(*args, **kwargs), 200
        except Exception as error:  # noqa: BLE001 - failures are measured
            result, status = None, type(error).__name__
        self.log.append({"source": source, "status": status, "cache": None, "ms": round(1000 * (time.monotonic() - started))})
        return result


def musicbrainz(seed):
    groups = answer(seed.get("releaseGroups"), "releaseGroups") or {}
    return [{"title": g["title"], "day": g.get("firstReleaseDate"), "kind": (g.get("primaryType") or "other").lower()}
            for g in groups.get("items", [])]


def itunes(name, calls):
    """Every exact-name artist profile with its collections. Profiles are kept apart: telling homonyms apart is
    part of what is measured."""
    query = urllib.parse.urlencode({"term": name, "entity": "musicArtist", "country": "ES", "limit": 25})
    found = calls.get("itunes", f"https://itunes.apple.com/search?{query}", ITUNES_GAP_S) or {}
    profiles = []
    for artist in found.get("results", []):
        if norm(artist.get("artistName")) != norm(name) or not artist.get("artistId"):
            continue
        url = f"https://itunes.apple.com/lookup?id={artist['artistId']}&entity=album&limit={ITUNES_LIMIT}&country=ES"
        page = calls.get("itunes", url, ITUNES_GAP_S) or {}
        default = calls.get("itunes", url.replace(f"&limit={ITUNES_LIMIT}", ""), ITUNES_GAP_S) or {}
        releases = []
        for c in page.get("results", []):
            if c.get("wrapperType") != "collection" or not c.get("collectionName"):
                continue
            c = metadata_only(c)
            releases.append({"title": c["collectionName"], "day": (c.get("releaseDate") or "")[:10] or None,
                             "kind": store_kind(c["collectionName"]), "tracks": c.get("trackCount"),
                             "credit": c.get("artistName"), "copyrightYear": copyright_year(c.get("copyright")),
                             "holder": copyright_holder(c.get("copyright")), "genre": c.get("primaryGenreName"),
                             "id": c.get("collectionId")})
        default_days = [(c.get("releaseDate") or "")[:10] for c in default.get("results", []) if c.get("wrapperType") == "collection"]
        profiles.append({"id": artist["artistId"], "genre": artist.get("primaryGenreName"), "releases": releases,
                         "truncated": len(releases) >= ITUNES_LIMIT, "defaultLimitCount": len(default_days),
                         "defaultLimitLatest": max(default_days, default=None)})
    return profiles


def itunes_search_release(name, title, calls):
    """A release missing from the artist's profiles, searched by artist and title: finds it under a collaboration
    or another profile."""
    query = urllib.parse.urlencode({"term": f"{name} {base_title(title)}", "entity": "album", "country": "ES", "limit": 10})
    found = calls.get("itunes", f"https://itunes.apple.com/search?{query}", ITUNES_GAP_S) or {}
    for c in found.get("results", []):
        if release_key(c.get("collectionName")) == release_key(title):
            return {"title": c["collectionName"], "credit": c.get("artistName"), "artistId": c.get("artistId"),
                    "day": (c.get("releaseDate") or "")[:10] or None}
    return None


def deezer(name, calls):
    found = calls.get("deezer", "https://api.deezer.com/search/artist?" + urllib.parse.urlencode({"q": name, "limit": 10}),
                      DEEZER_GAP_S) or {}
    profiles = []
    for artist in found.get("data", []):
        if norm(artist.get("name")) != norm(name) or not artist.get("id"):
            continue
        releases, url = [], f"https://api.deezer.com/artist/{int(artist['id'])}/albums?limit=100"
        while url and len(releases) < 1000:
            page = calls.get("deezer", url, DEEZER_GAP_S) or {}
            for a in page.get("data", []):
                a = metadata_only(a)
                releases.append({"title": a.get("title"), "day": a.get("release_date"), "kind": a.get("record_type"),
                                 "id": a.get("id")})
            url = page.get("next") if (page.get("next") or "").startswith("https://api.deezer.com/") else None
        profiles.append({"id": artist["id"], "fans": artist.get("nb_fan"), "releases": releases})
    return profiles


def youtube_music(name, calls, api):
    found = calls.timed("ytm", api.search, name, filter="artists", limit=5) or []
    exact = [a for a in found if norm(a.get("artist") or a.get("title")) == norm(name) and a.get("browseId")]
    if not exact:
        return []
    page = calls.timed("ytm", api.get_artist, exact[0]["browseId"]) or {}
    releases = []
    for kind in ("albums", "singles"):
        section = page.get(kind) or {}
        items = section.get("results") or []
        if section.get("browseId") and section.get("params"):
            items = calls.timed("ytm", api.get_artist_albums, section["browseId"], section["params"], limit=None) or items
        for item in items:
            releases.append({"title": item.get("title"), "year": str(item.get("year") or ""), "browseId": item.get("browseId"),
                             "kind": kind[:-1], "day": None})
    for release in releases:
        if (release["year"] or "0") < WINDOW_START[:4] or not release["browseId"]:
            continue
        album = calls.timed("ytm", api.get_album, release["browseId"]) or {}
        track = next((t for t in album.get("tracks") or [] if t.get("videoId")), None)
        if track:
            song = calls.timed("ytm", api.get_song, track["videoId"]) or {}
            micro = (song.get("microformat") or {}).get("microformatDataRenderer") or {}
            release["day"] = madrid_day(micro.get("publishDate") or micro.get("uploadDate"))
    return releases


def in_window(release):
    when = release.get("day") or release.get("year") or ""
    return when[: len(WINDOW_START)] >= WINDOW_START[: len(when)] if when else False


def compare(sources):
    """sources: {name: [release]} → per-source coverage of the union of recent releases, date precision, agreement."""
    keyed = {name: {} for name in sources}
    for name, releases in sources.items():
        for r in releases:
            key = release_key(r["title"])
            if key:
                keyed[name].setdefault(key, r)
    # A release is recent by the earliest date any source gives it: a re-upload re-dated by one store
    # (Deezer moved Hard GZ's 2020–2024 records to 2026-01-28) must not count as new.
    earliest = {}
    for releases in keyed.values():
        for key, r in releases.items():
            when = r.get("day") or r.get("year")
            if when:
                earliest[key] = min(earliest.get(key, when), when)
    recent = sorted(k for k, when in earliest.items() if in_window({"day": when}))
    per_source = {}
    for name in sources:
        have = [k for k in recent if k in keyed[name]]
        full = [k for k in have if precision(keyed[name][k].get("day")) == "day"]
        per_source[name] = {"known": len(have), "withDay": len(full), "share": pct(len(have), len(recent)),
                            "shareWithDay": pct(len(full), len(recent))}
    agreement = {}
    names = list(sources)
    for i, a in enumerate(names):
        for b in names[i + 1:]:
            both = [k for k in recent if precision((keyed[a].get(k) or {}).get("day")) == "day"
                    and precision((keyed[b].get(k) or {}).get("day")) == "day"]
            delta = [abs((date.fromisoformat(keyed[a][k]["day"]) - date.fromisoformat(keyed[b][k]["day"])).days) for k in both]
            agreement[f"{a}~{b}"] = {"compared": len(both), "sameDay": sum(d == 0 for d in delta),
                                     "withinOneDay": sum(d <= 1 for d in delta),
                                     "differ": sorted(([k, keyed[a][k]["day"], keyed[b][k]["day"]] for k, d in zip(both, delta, strict=True) if d > 1))}
    combos = {}
    for size in (2, 3):
        for combo in _combinations(names, size):
            dated = [k for k in recent if any(precision((keyed[c].get(k) or {}).get("day")) == "day" for c in combo)]
            combos["+".join(combo)] = {"withDay": len(dated), "share": pct(len(dated), len(recent))}
    only = {name: [k for k in recent if k in keyed[name] and all(k not in keyed[o] for o in names if o != name)]
            for name in names}
    return {"recent": len(recent), "perSource": per_source, "agreement": agreement, "combined": combos, "onlyIn": only}


def _combinations(names, size):
    if size == 0:
        return [()]
    return [(names[i], *rest) for i in range(len(names)) for rest in _combinations(names[i + 1:], size - 1)]


def choose_profile(profiles, reference_titles):
    """The profile whose catalogue shares most base titles with the reference (MusicBrainz and YouTube Music).
    Returns (profile, overlap, verdict): verdict is single, confirmed, tied, unconfirmed or none."""
    if not profiles:
        return None, 0, "none"
    scored = sorted(((len({release_key(r["title"]) for r in prof["releases"]} & reference_titles), prof) for prof in profiles),
                    key=lambda pair: -pair[0])
    best, prof = scored[0]
    if best == 0:
        return prof, 0, "unconfirmed"
    if len(profiles) == 1:
        return prof, best, "single"
    return prof, best, "tied" if scored[1][0] == best else "confirmed"


def reissues(store_releases, mb_releases):
    """Releases MusicBrainz also has, with the year each source gives: a later store year is an upload or reissue
    date instead of the original one. The copyright year of the store record is checked as the original."""
    mb = {release_key(r["title"]): r for r in mb_releases if precision(r.get("day"))}
    rows = []
    for r in store_releases:
        original = mb.get(release_key(r["title"]))
        if not original or not r.get("day"):
            continue
        rows.append({"title": r["title"], "store": r["day"], "musicbrainz": original["day"],
                     "yearsLate": int(r["day"][:4]) - int(original["day"][:4]), "copyrightYear": r.get("copyrightYear"),
                     "markedReissue": bool(REISSUE.search(words(r["title"])))})
    return rows


def suspects(name, store_releases, corroborated_keys):
    """Recent store releases with three low-confidence signals together: only the store knows them, they are
    credited to the artist alone, and their copyright holder is in none of the artist's corroborated releases.
    The store mixes homonyms into one profile (Nach, 21-12-2026). The holder alone never makes a suspect."""
    holders = {r.get("holder") for r in store_releases if release_key(r["title"]) in corroborated_keys} - {None}
    return [{"title": r["title"], "day": r["day"], "holder": r.get("holder"), "genre": r.get("genre")}
            for r in store_releases
            if in_window(r) and release_key(r["title"]) not in corroborated_keys
            and norm(r.get("credit")) == norm(name) and r.get("holder") not in holders]


def seed_study(seed, missing, calls, api):
    name = seed["name"]
    mb = musicbrainz(seed)
    it_profiles = itunes(name, calls)
    dz_profiles = deezer(name, calls)
    yt = youtube_music(name, calls, api)
    reference = {release_key(r["title"]) for r in mb + yt}
    it_profile, it_overlap, it_verdict = choose_profile(it_profiles, reference)
    dz_profile, dz_overlap, dz_verdict = choose_profile(dz_profiles, reference)
    it = it_profile["releases"] if it_profile else []
    dz = dz_profile["releases"] if dz_profile else []
    by_fans = max(dz_profiles, key=lambda prof: prof.get("fans") or 0) if dz_profiles else None

    def find(title, releases):
        return next((r for r in releases if release_key(r["title"]) == release_key(title)), None)

    other_profiles = [r for prof in it_profiles if prof is not it_profile for r in prof["releases"]]
    missing_rows = []
    for title in missing:
        hit, dz_hit = find(title, it), find(title, dz)
        row = {"title": title, "itunes": hit and hit["day"], "kind": hit and hit["kind"], "credit": hit and hit["credit"],
               "deezer": dz_hit and dz_hit["day"]}
        if not hit:
            found = find(title, other_profiles) or itunes_search_release(name, title, calls)
            row["itunesElsewhere"] = found and {"title": found["title"], "credit": found.get("credit"), "day": found.get("day")}
        missing_rows.append(row)

    recent_it = [r for r in it if in_window(r)]
    corroborated = {release_key(r["title"]) for r in mb + dz + yt}
    only_store = [r for r in recent_it if release_key(r["title"]) not in corroborated]
    return {
        "name": name,
        "itunesProfiles": [{"id": prof["id"], "genre": prof["genre"], "releases": len(prof["releases"]),
                            "recent": sum(in_window(r) for r in prof["releases"]), "truncated": prof["truncated"],
                            "defaultLimitCount": prof["defaultLimitCount"], "defaultLimitLatest": prof["defaultLimitLatest"],
                            "latest": max((r["day"] or "" for r in prof["releases"]), default=None)} for prof in it_profiles],
        "itunesChoice": {"id": it_profile and it_profile["id"], "overlap": it_overlap, "verdict": it_verdict},
        "deezerProfiles": [{"id": prof["id"], "fans": prof["fans"], "releases": len(prof["releases"])} for prof in dz_profiles],
        "deezerChoice": {"id": dz_profile and dz_profile["id"], "overlap": dz_overlap, "verdict": dz_verdict,
                         "sameAsMostFans": bool(by_fans and dz_profile and by_fans["id"] == dz_profile["id"])},
        "coverage": compare({"musicbrainz": mb, "itunes": it, "deezer": dz, "ytm": yt}),
        "missingInMusicBrainz": missing_rows,
        "itunesKinds": dict(Counter(r["kind"] for r in recent_it)),
        "itunesCollaborations": sorted({r["credit"] for r in it if norm(r["credit"]) != norm(name)}),
        "itunesOnly": [{"title": r["title"], "day": r["day"], "credit": r["credit"], "holder": r["holder"],
                        "genre": r["genre"]} for r in only_store],
        "itunesSuspects": suspects(name, it, corroborated),
        "future": {"itunes": sorted([r["title"], r["day"]] for r in it if (r["day"] or "") > TODAY),
                   "deezer": sorted([r["title"], r["day"]] for r in dz if (r["day"] or "") > TODAY),
                   "ytm": sorted([r["title"], r["day"]] for r in yt if (r["day"] or "") > TODAY)},
        "reissues": {"itunes": reissues(it, mb), "deezer": reissues(dz, mb)},
        "releases": {"musicbrainz": mb, "itunes": it, "deezer": dz,
                     "ytm": [{k: v for k, v in r.items() if k != "browseId"} for r in yt]},
    }


def summarize(seeds, calls):
    missing = [row | {"seed": s["name"]} for s in seeds for row in s["missingInMusicBrainz"]]
    distinct = {}
    for row in missing:
        distinct.setdefault(release_key(row["title"]), []).append(row)

    def dated(rows, source):
        return any(precision(r.get(source)) == "day" for r in rows)

    def late(source):
        rows = [r for s in seeds for r in s["reissues"][source]]
        later = [r for r in rows if r["yearsLate"] > 0]
        return {"compared": len(rows), "sameYear": sum(r["yearsLate"] == 0 for r in rows), "later": len(later),
                "laterByMoreThanOneYear": sum(r["yearsLate"] > 1 for r in rows),
                "earlier": sum(r["yearsLate"] < 0 for r in rows),
                "copyrightYearIsOriginalWhenLater": sum(r["copyrightYear"] == r["musicbrainz"][:4] for r in later),
                "examples": sorted([r["title"], r["musicbrainz"], r["store"], r["copyrightYear"]] for r in rows if r["yearsLate"] > 1)[:15]}

    totals = Counter()
    for s in seeds:
        cov = s["coverage"]
        totals["recent"] += cov["recent"]
        for name, row in cov["perSource"].items():
            totals[f"{name}.known"] += row["known"]
            totals[f"{name}.withDay"] += row["withDay"]
        for combo, row in cov["combined"].items():
            totals[f"{combo}.withDay"] += row["withDay"]
        for pair, row in cov["agreement"].items():
            for k in ("compared", "sameDay", "withinOneDay"):
                totals[f"{pair}.{k}"] += row[k]
    by_source = {}
    for entry in calls.log:
        by_source.setdefault(entry["source"], []).append(entry)
    cost = {s: {"requests": len(rows), "errors": sum(r["status"] != 200 for r in rows),
                "statuses": dict(Counter(str(r["status"]) for r in rows)),
                "cacheControl": sorted({r["cache"] for r in rows if r["cache"]}),
                "p50ms": p([r["ms"] for r in rows], 0.5), "p95ms": p([r["ms"] for r in rows], 0.95)}
            for s, rows in by_source.items()}
    return {
        "missingInMusicBrainz": {
            "entries": len(missing), "distinct": len(distinct),
            "itunesEntries": sum(precision(r["itunes"]) == "day" for r in missing),
            "itunesDistinct": sum(dated(rows, "itunes") for rows in distinct.values()),
            "itunesElsewhere": sorted({(r["title"], (r.get("itunesElsewhere") or {}).get("credit"),
                                        (r.get("itunesElsewhere") or {}).get("day")) for r in missing
                                       if not r["itunes"] and r.get("itunesElsewhere")}),
            "itunesNotFound": sorted({r["title"] for r in missing if not r["itunes"] and not r.get("itunesElsewhere")}),
            "deezerEntries": sum(precision(r["deezer"]) == "day" for r in missing),
            "deezerDistinct": sum(dated(rows, "deezer") for rows in distinct.values()),
        },
        "coverage": dict(totals),
        "itunesProfiles": {"seeds": len(seeds), "withHomonyms": sum(len(s["itunesProfiles"]) > 1 for s in seeds),
                           "verdicts": dict(Counter(s["itunesChoice"]["verdict"] for s in seeds)),
                           "truncated": sum(prof["truncated"] for s in seeds for prof in s["itunesProfiles"]),
                           "defaultLimitMissesLatest": sum(1 for s in seeds for prof in s["itunesProfiles"]
                                                           if (prof["defaultLimitLatest"] or "") < (prof["latest"] or ""))},
        "deezerProfiles": {"withHomonyms": sum(len(s["deezerProfiles"]) > 1 for s in seeds),
                           "verdicts": dict(Counter(s["deezerChoice"]["verdict"] for s in seeds)),
                           "mostFansDisagrees": sum(1 for s in seeds if s["deezerProfiles"] and not s["deezerChoice"]["sameAsMostFans"])},
        "itunesKinds": dict(sum((Counter(s["itunesKinds"]) for s in seeds), Counter())),
        "itunesOnly": {"recent": sum(len(s["itunesOnly"]) for s in seeds),
                       "credited": sum(1 for s in seeds for r in s["itunesOnly"] if norm(r["credit"]) == norm(s["name"])),
                       "suspects": sorted([s["name"], r["title"], r["holder"]] for s in seeds for r in s["itunesSuspects"])},
        "future": {src: sum(len(s["future"][src]) for s in seeds) for src in ("itunes", "deezer", "ytm")},
        "reissues": {"itunes": late("itunes"), "deezer": late("deezer")},
        "requests": cost,
    }


# Artists of large labels, which announce releases ahead: does a source list a release before its day?
FUTURE_SAMPLE = ["Taylor Swift", "Bad Bunny", "ROSALÍA", "Coldplay", "Metallica", "Lady Gaga", "Ed Sheeran",
                 "Billie Eilish", "The Weeknd", "Dua Lipa", "Quevedo", "Aitana", "Bizarrap", "Karol G", "Rauw Alejandro",
                 "Harry Styles", "Olivia Rodrigo", "Sabrina Carpenter", "Peso Pluma", "Feid"]


def future_probe(names, calls):
    """Releases dated after today in the most-followed exact-name profile of each source."""
    rows = []
    for name in names:
        print("·", name, file=sys.stderr)
        it = max(itunes(name, calls), key=lambda prof: len(prof["releases"]), default=None)
        dz = max(deezer(name, calls), key=lambda prof: prof.get("fans") or 0, default=None)
        rows.append({"name": name,
                     "itunes": sorted([r["title"], r["day"]] for r in (it or {}).get("releases", []) if (r["day"] or "") > TODAY),
                     "deezer": sorted([r["title"], r["day"]] for r in (dz or {}).get("releases", []) if (r["day"] or "") > TODAY),
                     "itunesTruncated": bool(it and it["truncated"])})
    return {"today": TODAY, "artists": len(rows), "withFutureItunes": sum(bool(r["itunes"]) for r in rows),
            "withFutureDeezer": sum(bool(r["deezer"]) for r in rows), "rows": rows}


def main():
    if sys.argv[1] == "--future":
        calls = Calls()
        report = future_probe(FUTURE_SAMPLE, calls)
        Path(sys.argv[2]).with_suffix(".json").write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
        return
    from ytmusicapi import YTMusic

    source, provider_report, target = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    data = json.loads(source.read_text())
    previous = {s["name"]: (s.get("calendar") or {}).get("recentMissingInMusicBrainz", [])
                for s in json.loads(provider_report.read_text())["seeds"]}
    api, calls = YTMusic(), Calls()
    seeds = []
    for seed in data["seeds"]:
        print("·", seed["name"], file=sys.stderr)
        seeds.append(seed_study(seed, previous.get(seed["name"], []), calls, api))
    report = {"source": source.name, "today": TODAY, "windowStart": WINDOW_START, "summary": summarize(seeds, calls),
              "seeds": seeds}
    target.with_suffix(".json").write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(f"→ {target.with_suffix('.json')}", file=sys.stderr)


if __name__ == "__main__":
    main()

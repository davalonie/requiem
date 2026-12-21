"""Storage measurements for #76: the 0.X layout against the 1.0 schema, with the same data.

- 0.X: the real DDL of play_events, playlists, downloads and playlist_imports (revision 5912539).
- 1.0: crates/requiem-store/migrations/requiem/*.sql, loaded as they are, so the measured schema is the
  implemented one.

Synthetic data with a fixed seed, built once and written into both layouts:
- 100,000 listens for two accounts (90 % / 10 %), 8,000 tracks by 1,500 artists;
- 200 playlists with their entries;
- 5,000 jobs: 4,000 downloads and 1,000 playlist imports. An import has 1 to 400 positions; 15 % of
  them wait for review with three candidates. The 0.X payload has the fields of `ImportJob` and
  `new_item`.

Every query is run on both layouts and **the results must be equal** before anything is timed. The
times are the median of 7 runs, done the way each layout must do it: 0.X decodes JSON in Python.

    .venv/bin/python tools/lab/storage_bench.py [--listens 100000] [--json out.json]
"""

import argparse
import hashlib
import json
import os
import random
import sqlite3
import statistics
import tempfile
import time
import uuid
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MIGRATIONS = ROOT / "crates/requiem-store/migrations/requiem"
DAY_MS = 86_400_000
NOW_MS = 1_797_000_000_000
OWNERS = {"u-ana": 1, "u-bruno": 2}

OLD_SCHEMA = """
PRAGMA journal_mode=WAL;
CREATE TABLE play_events ( owner TEXT NOT NULL, id TEXT NOT NULL, payload TEXT NOT NULL, created INTEGER NOT NULL, canonical TEXT, PRIMARY KEY(owner, id) );
CREATE TABLE playlists ( id TEXT PRIMARY KEY, owner TEXT NOT NULL, name TEXT NOT NULL, revision INTEGER NOT NULL, items TEXT NOT NULL, updated INTEGER NOT NULL );
CREATE INDEX playlists_owner ON playlists(owner);
CREATE TABLE downloads (id TEXT PRIMARY KEY, video_id TEXT NOT NULL, artist TEXT NOT NULL, title TEXT NOT NULL, album TEXT, source TEXT, status TEXT NOT NULL DEFAULT 'pending', error TEXT, file_path TEXT, file_size_bytes INTEGER, started_at INTEGER NOT NULL, completed_at INTEGER, username TEXT);
CREATE TABLE playlist_imports (id TEXT PRIMARY KEY, owner TEXT NOT NULL, payload TEXT NOT NULL, updated_at REAL NOT NULL);
"""


def uid(rnd):
    return str(uuid.UUID(int=rnd.getrandbits(128), version=4))


def synthetic(listens, seed=59076):
    rnd = random.Random(seed)
    artists = [(f"Artist {i}", uid(rnd)) for i in range(1500)]
    tracks = []
    for i in range(8000):
        name, mbid = artists[min(int(rnd.paretovariate(1.2)) - 1, 1499) if rnd.random() < 0.7 else rnd.randrange(1500)]
        tracks.append({"source": "navidrome" if rnd.random() < 0.8 else "youtube", "source_id": f"t{i:05d}x{rnd.getrandbits(32):08x}",
                       "title": f"Song {i}", "artist": name, "album": f"Album {i // 12}",
                       "duration": float(rnd.randint(120, 420)),
                       "recording_mbid": uid(rnd) if rnd.random() < 0.4 else None,
                       "artist_mbids": [mbid] if rnd.random() < 0.6 else [],
                       "isrc": f"ES{rnd.choice('ABCDEF')}{rnd.randint(10, 99)}{rnd.randint(2000000, 2699999)}" if rnd.random() < 0.3 else None})
    events = []
    for n in range(listens):
        track = tracks[min(int(rnd.paretovariate(1.05)) - 1, 7999) if rnd.random() < 0.6 else rnd.randrange(8000)]
        started = (NOW_MS - rnd.randrange(3 * 365 * DAY_MS)) // 1000
        listened = round(track["duration"] * rnd.uniform(0.5, 1), 1)
        events.append({"owner": "u-ana" if n % 10 else "u-bruno", "id": uid(rnd), "track": track, "started_at": started,
                       "listened_seconds": listened, "received": started + int(listened) + rnd.randint(0, 3600)})
    playlists = []
    for p in range(200):
        size = min(500, int(rnd.expovariate(1 / 150)) + 1)
        playlists.append({"owner": "u-ana" if p % 5 else "u-bruno", "id": uid(rnd),
                          "items": [{"id": uid(rnd), "track": rnd.choice(tracks)} for _ in range(size)]})
    downloads, imports = [], []
    for j in range(5000):
        owner = "u-ana" if j % 4 else "u-bruno"
        created = (NOW_MS - rnd.randrange(365 * DAY_MS)) // 1000
        if j % 5:
            downloads.append({"owner": owner, "id": uid(rnd), "track": rnd.choice(tracks), "created": created,
                              "state": rnd.choices(["done", "error", "running", "pending"], [90, 7, 2, 1])[0],
                              "size": rnd.randint(2_000_000, 12_000_000)})
            continue
        positions = []
        for _ in range(min(400, int(rnd.expovariate(1 / 60)) + 1)):
            review = rnd.random() < 0.15
            positions.append({"track": rnd.choice(tracks), "review": review,
                              "state": "review" if review else rnd.choices(["ready", "skipped", "download_failed"], [85, 10, 5])[0],
                              "candidates": [rnd.choice(tracks) for _ in range(3)] if review else []})
        imports.append({"owner": owner, "id": uid(rnd), "created": created, "positions": positions,
                        "state": rnd.choices(["done", "running", "error"], [90, 6, 4])[0]})
    return tracks, events, playlists, downloads, imports


def listen_payload(e):
    t = e["track"]
    return json.dumps({"id": e["id"], "track": {k: t[k] for k in ("source", "source_id", "title", "artist", "album", "duration",
                                                                 "recording_mbid", "artist_mbids", "isrc")},
                       "started_at": e["started_at"], "listened_seconds": e["listened_seconds"]})


def old_import_payload(imp):
    """The fields of ImportJob and new_item (routes/import_playlist.py)."""
    def track(t):
        return {k: t[k] for k in ("source", "source_id", "title", "artist", "album", "duration", "isrc")}
    items = [{"track": track(p["track"]), "state": p["state"],
              "candidates": [{"track": track(c), "score": 80, "title_match": True, "artist_match": True,
                              "duration_delta": 2.0, "reasons": ["title", "artist"]} for c in p["candidates"]],
              "selected": None, "song_id": None if p["review"] else f"nd{i}", "outcome": None,
              "timings": {"search_ms": 812, "download_ms": 4130}, "reason": "ambiguous" if p["review"] else None,
              "choice_revision": 0, "review_order": i} for i, p in enumerate(imp["positions"])]
    return json.dumps({"import_id": imp["id"], "name": "Imported list", "total": len(items), "username": "nd:" + imp["owner"],
                       "status": imp["state"], "current": len(items), "downloaded": 0, "existing": 0, "failed": 0,
                       "playlist_id": None, "error": None, "failures": [], "items": items, "revision": 1, "timings": {},
                       "playlist_base": [], "create_intent": False, "review_only": False, "cancelled": False,
                       "phase": "playlist", "durable": True, "source_url": ""})


def build_old(path, data):
    tracks, events, playlists, downloads, imports = data
    c = sqlite3.connect(path)
    c.executescript(OLD_SCHEMA)
    with c:
        c.executemany("INSERT INTO play_events VALUES (?,?,?,?,NULL)",
                      [(e["owner"], e["id"], listen_payload(e), e["received"]) for e in events])
        c.executemany("INSERT INTO playlists VALUES (?,?,?,1,?,0)",
                      [(p["id"], p["owner"], "list", json.dumps(p["items"])) for p in playlists])
        c.executemany("INSERT INTO downloads VALUES (?,?,?,?,?,'youtube',?,NULL,NULL,?,?,?,?)",
                      [(d["id"], d["track"]["source_id"], d["track"]["artist"], d["track"]["title"], d["track"]["album"],
                        d["state"], d["size"], d["created"], d["created"] + 60 if d["state"] == "done" else None,
                        "nd:" + d["owner"]) for d in downloads])
        c.executemany("INSERT INTO playlist_imports VALUES (?,?,?,?)",
                      [(i["id"], "nd:" + i["owner"], old_import_payload(i), i["created"]) for i in imports])
    return c


def digest(*parts):
    return hashlib.sha256(json.dumps(parts, ensure_ascii=False, separators=(",", ":")).encode()).digest()[:16]


def build_new(path, data):
    tracks, events, playlists, downloads, imports = data
    c = sqlite3.connect(path)
    c.execute("PRAGMA journal_mode=WAL")
    c.execute("PRAGMA foreign_keys=ON")
    for script in sorted(MIGRATIONS.glob("*.sql")):
        c.executescript(script.read_text())
    with c:
        for owner, account in OWNERS.items():
            c.execute("INSERT INTO accounts VALUES (?,?,?,'user','active',0,0)", (account, owner, owner))
        artist_ids, track_ids, report_ids = {}, {}, {}
        for t in tracks:
            mbid = (t["artist_mbids"] or [None])[0]
            if t["artist"] not in artist_ids:
                artist_ids[t["artist"]] = c.execute(
                    "INSERT INTO artists(name, mbid) VALUES (?, ?) ON CONFLICT(mbid) DO UPDATE SET name = name RETURNING id",
                    (t["artist"], mbid)).fetchone()[0]
            recording = None
            if t["recording_mbid"]:
                recording = c.execute("INSERT INTO recordings(mbid) VALUES (?) RETURNING id", (t["recording_mbid"],)).fetchone()[0]
                if t["isrc"]:
                    c.execute("INSERT OR IGNORE INTO recording_isrcs VALUES (?, ?, 'tag')", (t["isrc"], recording))
            tid = c.execute("INSERT INTO tracks(source, source_id, title, artist_credit, album, duration_ms, isrc, recording_id, "
                            "recording_link, first_seen_at_ms) VALUES (?,?,?,?,?,?,?,?,?,0) RETURNING id",
                            (t["source"], t["source_id"], t["title"], t["artist"], t["album"], int(t["duration"] * 1000), t["isrc"],
                             recording, "reported" if recording else "none")).fetchone()[0]
            track_ids[t["source_id"]] = tid
            c.execute("INSERT INTO track_artists VALUES (?, ?, 0, 'main')", (tid, artist_ids[t["artist"]]))
            report_ids[t["source_id"]] = c.execute(
                "INSERT INTO track_reports(digest, source, source_id, title, artist_credit, album, duration_ms, isrc, recording_mbid, "
                "artist_mbids) VALUES (?,?,?,?,?,?,?,?,?,?) RETURNING id",
                (digest(t), t["source"], t["source_id"], t["title"], t["artist"], t["album"], int(t["duration"] * 1000), t["isrc"],
                 t["recording_mbid"], json.dumps(t["artist_mbids"]))).fetchone()[0]
        c.executemany("INSERT INTO listens(account_id, event_id, track_id, report_id, played_at_ms, received_at_ms, listened_ms, "
                      "content_hash) VALUES (?,?,?,?,?,?,?,?)",
                      [(OWNERS[e["owner"]], uuid.UUID(e["id"]).bytes, track_ids[e["track"]["source_id"]], report_ids[e["track"]["source_id"]],
                        e["started_at"] * 1000, e["received"] * 1000, round(e["listened_seconds"] * 1000),
                        digest(listen_payload(e))) for e in events])
        for p in playlists:
            pid = c.execute("INSERT INTO playlists(public_id, account_id, name, revision, updated_at_ms) VALUES (?,?,?,1,0) RETURNING id",
                            (uuid.UUID(p["id"]).bytes, OWNERS[p["owner"]], "list")).fetchone()[0]
            c.executemany("INSERT INTO playlist_entries VALUES (?,?,?,?,?)",
                          [(pid, i, uuid.UUID(it["id"]).bytes, track_ids[it["track"]["source_id"]],
                            report_ids[it["track"]["source_id"]]) for i, it in enumerate(p["items"])])
        state = {"done": "done", "error": "error", "running": "running", "pending": "queued"}
        for d in downloads:
            done = (d["created"] + 60) * 1000 if d["state"] == "done" else None
            jid = c.execute("INSERT INTO jobs(public_id, account_id, kind, state, created_at_ms, updated_at_ms, finished_at_ms) "
                            "VALUES (?,?,'download',?,?,?,?) RETURNING id",
                            (uuid.UUID(d["id"]).bytes, OWNERS[d["owner"]], state[d["state"]], d["created"] * 1000, d["created"] * 1000,
                             done)).fetchone()[0]
            c.execute("INSERT INTO downloads(account_id, job_id, video_id, track_id, file_size_bytes, completed_at_ms) VALUES (?,?,?,?,?,?)",
                      (OWNERS[d["owner"]], jid, d["track"]["source_id"], track_ids[d["track"]["source_id"]], d["size"], done))
        for imp in imports:
            jid = c.execute("INSERT INTO jobs(public_id, account_id, kind, state, created_at_ms, updated_at_ms, revision) "
                            "VALUES (?,?,'playlist_import',?,?,?,1) RETURNING id",
                            (uuid.UUID(imp["id"]).bytes, OWNERS[imp["owner"]], imp["state"], imp["created"] * 1000,
                             imp["created"] * 1000)).fetchone()[0]
            c.execute("INSERT INTO imports(job_id, source_kind, source_ref, source_name) "
                      "VALUES (?, 'file', 'list.csv', 'Imported list')", (jid,))
            for i, p in enumerate(imp["positions"]):
                c.execute("INSERT INTO import_positions(job_id, position, report_id, state, track_id, updated_at_ms) VALUES (?,?,?,?,?,0)",
                          (jid, i, report_ids[p["track"]["source_id"]], p["state"],
                           None if p["review"] else track_ids[p["track"]["source_id"]]))
                c.executemany("INSERT INTO import_candidates VALUES (?,?,?,?,80,?)",
                              [(jid, i, r, track_ids[cand["source_id"]], '{"title":true,"artist":true,"durationDelta":2.0}')
                               for r, cand in enumerate(p["candidates"])])
    c.execute("ANALYZE")
    return c


def timed(fn, repeat=7):
    samples = []
    for _ in range(repeat):
        started = time.perf_counter()
        fn()
        samples.append((time.perf_counter() - started) * 1000)
    return round(statistics.median(samples), 3)


def plan(c, sql, args=()):
    return [row[3] for row in c.execute("EXPLAIN QUERY PLAN " + sql, args)]


def queries(old, new, data):
    """name → (0.X way, 1.0 way). Both must return the same value."""
    tracks, events, playlists, downloads, imports = data
    month_s = NOW_MS // 1000 - 30 * 86400
    big = max((i for i in imports if i["owner"] == "u-ana"), key=lambda i: len(i["positions"]))
    big_job = new.execute("SELECT id FROM jobs WHERE public_id = ?", (uuid.UUID(big["id"]).bytes,)).fetchone()[0]

    def old_listens():
        return [json.loads(p) for (p,) in old.execute("SELECT payload FROM play_events WHERE owner='u-ana'")]

    def old_recent50():
        rows = sorted(old_listens(), key=lambda e: (e["started_at"], e["id"]), reverse=True)
        return [e["id"] for e in rows[:50]]

    def old_by_artist(limit=None, since=None):
        rows = old_listens()
        if limit is not None:
            rows = sorted(rows, key=lambda e: (e["started_at"], e["id"]), reverse=True)[:limit]
        return dict(Counter(e["track"]["artist"] for e in rows if since is None or e["started_at"] >= since))

    def old_not_heard():
        heard = {e["track"]["source_id"] for e in old_listens() if e["started_at"] >= month_s}
        return sorted({it["track"]["source_id"] for (items,) in old.execute("SELECT items FROM playlists WHERE owner='u-ana'")
                       for it in json.loads(items)} - heard)

    def old_active():
        running = old.execute("SELECT count(*) FROM downloads WHERE username='nd:u-ana' AND status IN ('pending','running')").fetchone()[0]
        return running + sum(json.loads(p)["status"] == "running"
                             for (p,) in old.execute("SELECT payload FROM playlist_imports WHERE owner='nd:u-ana'"))

    def old_import():
        return json.loads(old.execute("SELECT payload FROM playlist_imports WHERE id=?", (big["id"],)).fetchone()[0])

    some = events[1]
    return big, big_job, {
        "recent50": (old_recent50, lambda: [str(uuid.UUID(bytes=b)) for (b,) in new.execute(
            "SELECT event_id FROM listens WHERE account_id=1 ORDER BY played_at_ms DESC, event_id DESC LIMIT 50")]),
        "monthByArtist": (lambda: old_by_artist(since=month_s), lambda: dict(new.execute(
            "SELECT a.name, count(*) FROM listens l JOIN track_artists ta ON ta.track_id = l.track_id AND ta.position = 0 "
            "JOIN artists a ON a.id = ta.artist_id WHERE l.account_id = 1 AND l.played_at_ms >= ? GROUP BY a.id",
            (month_s * 1000,)).fetchall())),
        "profile5000": (lambda: old_by_artist(limit=5000), lambda: dict(new.execute(
            "SELECT a.name, count(*) FROM (SELECT track_id FROM listens WHERE account_id = 1 "
            "ORDER BY played_at_ms DESC, event_id DESC LIMIT 5000) r JOIN track_artists ta ON ta.track_id = r.track_id "
            "AND ta.position = 0 JOIN artists a ON a.id = ta.artist_id GROUP BY a.id").fetchall())),
        "playlistTracksNotHeardThisMonth": (old_not_heard, lambda: [r[0] for r in new.execute(
            "SELECT DISTINCT t.source_id FROM playlist_entries e JOIN playlists p ON p.id = e.playlist_id "
            "JOIN tracks t ON t.id = e.track_id WHERE p.account_id = 1 AND NOT EXISTS (SELECT 1 FROM listens l "
            "WHERE l.account_id = 1 AND l.track_id = e.track_id AND l.played_at_ms >= ?) ORDER BY t.source_id",
            (month_s * 1000,))]),
        "downloads50": (
            lambda: [r[0] for r in old.execute(
                "SELECT id FROM downloads WHERE username='nd:u-ana' ORDER BY started_at DESC, id DESC LIMIT 50")],
            lambda: [str(uuid.UUID(bytes=r[0])) for r in new.execute(
                "SELECT public_id FROM jobs WHERE account_id=1 AND kind='download' ORDER BY created_at_ms DESC, public_id DESC LIMIT 50")]),
        "activeJobs": (old_active, lambda: new.execute(
            "SELECT count(*) FROM jobs WHERE state IN ('queued','running','paused','review') AND account_id=1").fetchone()[0]),
        "reviewPage50": (
            lambda: [(i, it["track"]["title"], len(it["candidates"])) for i, it in enumerate(old_import()["items"])
                     if it["state"] == "review"][:50],
            lambda: [tuple(r) for r in new.execute(
                "SELECT p.position, r.title, (SELECT count(*) FROM import_candidates c WHERE c.job_id = p.job_id "
                "AND c.position = p.position) FROM import_positions p JOIN track_reports r ON r.id = p.report_id "
                "WHERE p.job_id = ? AND p.state = 'review' ORDER BY p.position LIMIT 50", (big_job,))]),
        "importProgress": (lambda: dict(Counter(it["state"] for it in old_import()["items"])), lambda: dict(new.execute(
            "SELECT state, count FROM import_progress WHERE job_id = ? AND count > 0", (big_job,)).fetchall())),
        "duplicateCheck": (
            lambda: old.execute("SELECT payload FROM play_events WHERE owner=? AND id=?",
                                (some["owner"], some["id"])).fetchone()[0] == listen_payload(some),
            lambda: new.execute("SELECT content_hash FROM listens WHERE account_id=? AND event_id=?",
                                (OWNERS[some["owner"]], uuid.UUID(some["id"]).bytes)).fetchone()[0] == digest(listen_payload(some))),
    }


def run(listens):
    data = synthetic(listens)
    events = data[1]
    folder = Path(tempfile.mkdtemp(prefix="requiem-storage-"))
    started = time.perf_counter()
    old = build_old(folder / "old.db", data)
    old_build = (time.perf_counter() - started) * 1000
    started = time.perf_counter()
    new = build_new(folder / "new.db", data)
    new_build = (time.perf_counter() - started) * 1000
    big, big_job, q = queries(old, new, data)

    results, mismatches = {}, []
    for name, (a, b) in q.items():
        ra, rb = a(), b()
        if ra != rb:
            mismatches.append(name)
            continue
        results[name] = {"equalResults": True, "size": len(ra) if hasattr(ra, "__len__") else ra,
                         "oldMs": timed(a), "newMs": timed(b)}
    if mismatches:
        raise SystemExit(f"results differ, nothing timed for: {mismatches}")

    # One review decision: 0.X serializes the whole import again; 1.0 writes one decision and one position.
    review_pos = next(i for i, p in enumerate(big["positions"]) if p["review"])
    written = {}

    def old_decide():
        payload = json.loads(old.execute("SELECT payload FROM playlist_imports WHERE id=?", (big["id"],)).fetchone()[0])
        payload["items"][review_pos]["choice_revision"] += 1
        text = json.dumps(payload)
        written["old"] = len(text.encode())
        with old:
            old.execute("UPDATE playlist_imports SET payload=?, updated_at=? WHERE id=?", (text, time.time(), big["id"]))

    def new_decide():
        with new:
            new.execute("INSERT INTO import_decisions(job_id, position, decision, candidate_rank, decided_by, decided_at_ms) "
                        "VALUES (?, ?, 'accept', 0, 'user', 0)", (big_job, review_pos))
            new.execute("UPDATE import_positions SET revision = revision + 1, updated_at_ms = 0 WHERE job_id=? AND position=?",
                        (big_job, review_pos))

    results["saveOneDecision"] = {"positions": len(big["positions"]), "oldMs": timed(old_decide), "newMs": timed(new_decide),
                                  "oldBytesSerialized": written["old"]}

    def insert_new(e):
        with new:
            new.execute("INSERT INTO listens(account_id, event_id, track_id, report_id, played_at_ms, received_at_ms, listened_ms, "
                        "content_hash) SELECT 1, ?, t.id, r.id, ?, ?, ?, ? FROM tracks t JOIN track_reports r ON r.digest = ? "
                        "WHERE t.source = ? AND t.source_id = ?",
                        (uuid.uuid4().bytes, e["started_at"] * 1000, e["received"] * 1000, round(e["listened_seconds"] * 1000),
                         digest(listen_payload(e)), digest(e["track"]), e["track"]["source"], e["track"]["source_id"]))

    def insert_old(e):
        with old:
            old.execute("INSERT INTO play_events VALUES (?,?,?,?,NULL)", ("u-ana", str(uuid.uuid4()), listen_payload(e), e["received"]))

    for name, fn in (("insertListenOld", insert_old), ("insertListenNew", insert_new)):
        started = time.perf_counter()
        for e in events[:500]:
            fn(e)
        results[name] = {"msPerListen": round((time.perf_counter() - started) * 1000 / 500, 3)}
    inserted = new.execute("SELECT count(*) FROM listens").fetchone()[0]
    if inserted != len(events) + 500:
        raise SystemExit(f"1.0 inserted {inserted - len(events)} of 500 listens")

    for c in (old, new):
        c.execute("PRAGMA wal_checkpoint(TRUNCATE)")

    def objects(c):
        try:
            return dict(c.execute("SELECT name, sum(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC").fetchall())
        except sqlite3.OperationalError:
            return {}

    plans = {
        "recent50": plan(new, "SELECT event_id FROM listens WHERE account_id=1 ORDER BY played_at_ms DESC, event_id DESC LIMIT 50"),
        "monthByArtist": plan(new, "SELECT ta.artist_id, count(*) FROM listens l JOIN track_artists ta ON ta.track_id = l.track_id "
                                   "AND ta.position = 0 WHERE l.account_id = 1 AND l.played_at_ms >= ? GROUP BY ta.artist_id", (0,)),
        "downloads50": plan(new, "SELECT public_id FROM jobs WHERE account_id=1 AND kind='download' ORDER BY created_at_ms DESC LIMIT 50"),
        "reviewPage50": plan(new, "SELECT position FROM import_positions WHERE job_id=? AND state='review' ORDER BY position LIMIT 50",
                             (big_job,)),
        "activeJobs": plan(new, "SELECT count(*) FROM jobs WHERE state IN ('queued','running','paused','review') AND account_id=1"),
    }
    return {"sqlite": sqlite3.sqlite_version, "listens": len(events), "downloads": len(data[3]), "imports": len(data[4]),
            "importPositions": sum(len(i["positions"]) for i in data[4]), "playlistEntries": sum(len(p["items"]) for p in data[2]),
            "buildMs": {"old": round(old_build), "new": round(new_build)}, "queries": results,
            "sizes": {"oldBytes": os.path.getsize(folder / "old.db"), "newBytes": os.path.getsize(folder / "new.db")},
            "oldObjects": objects(old), "newObjects": objects(new), "plans": plans}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--listens", type=int, default=100_000)
    parser.add_argument("--json")
    args = parser.parse_args()
    report = run(args.listens)
    text = json.dumps(report, indent=2, ensure_ascii=False)
    if args.json:
        Path(args.json).write_text(text + "\n")
    print(text)


if __name__ == "__main__":
    main()

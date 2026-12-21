"""Storage measurements for the 1.0 schema proposal (#76): 0.X layout against the proposed one.

Builds both layouts in a temporary folder with the same synthetic data (fixed seed). The new one is the proposal of
docs/multiplatform/storage.md: integer keys, client UUIDs as 16-byte BLOBs, the indexes listed there: 100,000 listens for two
accounts (90 % / 10 %), 8,000 tracks by 1,500 artists, 5,000 jobs, 200 playlists with 30,000 entries. Then times the
queries the application makes, the way each layout must make them (0.X decodes JSON in the application), and prints
EXPLAIN QUERY PLAN and file sizes.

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

DAY_MS = 86_400_000
NOW_MS = 1_797_000_000_000


def synthetic(listens, seed=59076):
    rnd = random.Random(seed)
    artists = [(f"artist-{i}", str(uuid.UUID(int=rnd.getrandbits(128), version=4))) for i in range(1500)]
    tracks = []
    for i in range(8000):
        name, mbid = artists[min(int(rnd.paretovariate(1.2)) - 1, 1499) if rnd.random() < 0.7 else rnd.randrange(1500)]
        tracks.append({"source": "navidrome" if rnd.random() < 0.8 else "youtube", "source_id": f"t{i:05d}x{rnd.getrandbits(32):08x}",
                       "title": f"Song {i} {'ñ' * (i % 3)}", "artist": name, "album": f"Album {i // 12}",
                       "duration": float(rnd.randint(120, 420)), "recording_mbid": str(uuid.UUID(int=rnd.getrandbits(128), version=4)) if rnd.random() < 0.4 else None,
                       "artist_mbids": [mbid] if rnd.random() < 0.6 else [], "isrc": f"ES{rnd.choice('ABCDEF')}{rnd.randint(10, 99)}{rnd.randint(2000000, 2699999)}" if rnd.random() < 0.3 else None})
    events = []
    for n in range(listens):
        owner = "u-ana" if n % 10 else "u-bruno"
        track = tracks[min(int(rnd.paretovariate(1.05)) - 1, 7999) if rnd.random() < 0.6 else rnd.randrange(8000)]
        started = NOW_MS - rnd.randrange(3 * 365 * DAY_MS)
        events.append({"owner": owner, "id": str(uuid.UUID(int=rnd.getrandbits(128), version=4)), "track": track,
                       "started_at": started // 1000, "listened_seconds": track["duration"] * rnd.uniform(0.5, 1)})
    jobs = [{"owner": "u-ana" if j % 4 else "u-bruno", "id": str(uuid.UUID(int=rnd.getrandbits(128), version=4)),
             "kind": rnd.choice(["download", "playlist_import", "import_batch"]),
             "state": rnd.choices(["done", "error", "running", "queued"], [90, 7, 2, 1])[0],
             "updated": NOW_MS - rnd.randrange(365 * DAY_MS), "track": rnd.choice(tracks)} for j in range(5000)]
    playlists = []
    for p in range(200):
        size = min(500, int(rnd.expovariate(1 / 150)) + 1)
        playlists.append({"owner": "u-ana" if p % 5 else "u-bruno", "id": str(uuid.UUID(int=rnd.getrandbits(128), version=4)),
                          "items": [{"id": str(uuid.UUID(int=rnd.getrandbits(128), version=4)), "track": rnd.choice(tracks)} for _ in range(size)]})
    return tracks, events, jobs, playlists


def old_layout(path, tracks, events, jobs, playlists):
    c = sqlite3.connect(path)
    c.executescript("""
        PRAGMA journal_mode=WAL;
        CREATE TABLE play_events (owner TEXT NOT NULL, id TEXT NOT NULL, payload TEXT NOT NULL, created INTEGER NOT NULL,
            canonical TEXT, PRIMARY KEY(owner, id));
        CREATE TABLE playlists (id TEXT PRIMARY KEY, owner TEXT NOT NULL, name TEXT NOT NULL, revision INTEGER NOT NULL,
            items TEXT NOT NULL, updated INTEGER NOT NULL);
        CREATE INDEX playlists_owner ON playlists(owner);
        CREATE TABLE downloads (id TEXT PRIMARY KEY, video_id TEXT NOT NULL, artist TEXT NOT NULL, title TEXT NOT NULL,
            album TEXT, source TEXT, status TEXT NOT NULL DEFAULT 'pending', error TEXT, file_path TEXT,
            file_size_bytes INTEGER, started_at INTEGER NOT NULL, completed_at INTEGER, username TEXT);
    """)
    with c:
        c.executemany("INSERT INTO play_events VALUES (?,?,?,?,NULL)",
                      [(e["owner"], e["id"], json.dumps({k: e[k] for k in ("id", "track", "started_at", "listened_seconds")}),
                        e["started_at"]) for e in events])
        c.executemany("INSERT INTO playlists VALUES (?,?,?,1,?,0)",
                      [(p["id"], p["owner"], "list", json.dumps(p["items"])) for p in playlists])
        c.executemany("INSERT INTO downloads VALUES (?,?,?,?,NULL,'youtube',?,NULL,NULL,NULL,?,NULL,?)",
                      [(j["id"], j["track"]["source_id"], j["track"]["artist"], j["track"]["title"], j["state"],
                        j["updated"] // 1000, "nd:" + j["owner"]) for j in jobs])
    return c


NEW_SCHEMA = """
PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE accounts (id INTEGER PRIMARY KEY, navidrome_user_id TEXT NOT NULL UNIQUE) STRICT;
CREATE TABLE artists (id INTEGER PRIMARY KEY, name TEXT NOT NULL, mbid TEXT UNIQUE) STRICT;
CREATE TABLE recordings (id INTEGER PRIMARY KEY, mbid TEXT UNIQUE) STRICT;
CREATE TABLE recording_isrcs (recording_id INTEGER NOT NULL REFERENCES recordings(id) ON DELETE CASCADE,
    isrc TEXT NOT NULL, PRIMARY KEY (isrc, recording_id)) STRICT, WITHOUT ROWID;
CREATE TABLE tracks (id INTEGER PRIMARY KEY, source TEXT NOT NULL, source_id TEXT NOT NULL, title TEXT NOT NULL,
    artist_credit TEXT NOT NULL, album TEXT NOT NULL, duration_ms INTEGER, recording_id INTEGER REFERENCES recordings(id),
    UNIQUE (source, source_id)) STRICT;
CREATE TABLE track_artists (track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL, artist_id INTEGER NOT NULL REFERENCES artists(id),
    PRIMARY KEY (track_id, position)) STRICT, WITHOUT ROWID;
CREATE INDEX track_artists_artist ON track_artists(artist_id);
CREATE TABLE listens (id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    event_id BLOB NOT NULL, track_id INTEGER NOT NULL REFERENCES tracks(id), started_at_ms INTEGER NOT NULL,
    listened_ms INTEGER NOT NULL, content_hash BLOB NOT NULL, UNIQUE (account_id, event_id)) STRICT;
CREATE INDEX listens_account_started ON listens(account_id, started_at_ms);
CREATE INDEX listens_account_track ON listens(account_id, track_id, started_at_ms);
CREATE TABLE playlists (id INTEGER PRIMARY KEY, public_id BLOB NOT NULL UNIQUE,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE, name TEXT NOT NULL,
    revision INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL) STRICT;
CREATE INDEX playlists_account ON playlists(account_id);
CREATE TABLE playlist_entries (playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL, entry_id BLOB NOT NULL, track_id INTEGER NOT NULL REFERENCES tracks(id),
    PRIMARY KEY (playlist_id, position), UNIQUE (playlist_id, entry_id)) STRICT, WITHOUT ROWID;
CREATE INDEX playlist_entries_track ON playlist_entries(track_id);
CREATE TABLE jobs (id BLOB PRIMARY KEY, account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    kind TEXT NOT NULL, state TEXT NOT NULL, created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
    payload TEXT NOT NULL) STRICT, WITHOUT ROWID;
CREATE INDEX jobs_account_kind_updated ON jobs(account_id, kind, updated_at_ms);
CREATE INDEX jobs_active ON jobs(state, updated_at_ms) WHERE state IN ('queued', 'running');
CREATE TABLE downloads (job_id BLOB PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE, account_id INTEGER NOT NULL,
    video_id TEXT NOT NULL, track_id INTEGER REFERENCES tracks(id), file_size_bytes INTEGER,
    completed_at_ms INTEGER) STRICT, WITHOUT ROWID;
CREATE INDEX downloads_video ON downloads(video_id);
CREATE INDEX downloads_account_completed ON downloads(account_id, completed_at_ms);
"""


def uid(text):
    """A client UUID as the 16 bytes 1.0 stores."""
    return uuid.UUID(text).bytes


def content_hash(event):
    canonical = json.dumps({k: event[k] for k in ("id", "track", "started_at", "listened_seconds")}, sort_keys=True,
                           separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(canonical.encode()).digest()[:16]


def new_layout(path, tracks, events, jobs, playlists):
    c = sqlite3.connect(path)
    c.executescript(NEW_SCHEMA)
    with c:
        c.executemany("INSERT INTO accounts(navidrome_user_id) VALUES (?)", [("u-ana",), ("u-bruno",)])
        account = {"u-ana": 1, "u-bruno": 2}
        artist_ids, track_ids = {}, {}
        for t in tracks:
            if t["artist"] not in artist_ids:
                cur = c.execute("INSERT INTO artists(name, mbid) VALUES (?, ?) ON CONFLICT(mbid) DO UPDATE SET name=name RETURNING id",
                                (t["artist"], (t["artist_mbids"] or [None])[0]))
                artist_ids[t["artist"]] = cur.fetchone()[0]
            recording = None
            if t["recording_mbid"]:
                recording = c.execute("INSERT INTO recordings(mbid) VALUES (?) RETURNING id", (t["recording_mbid"],)).fetchone()[0]
                if t["isrc"]:
                    c.execute("INSERT OR IGNORE INTO recording_isrcs VALUES (?, ?)", (recording, t["isrc"]))
            track_ids[t["source_id"]] = c.execute(
                "INSERT INTO tracks(source, source_id, title, artist_credit, album, duration_ms, recording_id) "
                "VALUES (?,?,?,?,?,?,?) RETURNING id",
                (t["source"], t["source_id"], t["title"], t["artist"], t["album"], int(t["duration"] * 1000), recording)).fetchone()[0]
            c.execute("INSERT INTO track_artists VALUES (?, 0, ?)", (track_ids[t["source_id"]], artist_ids[t["artist"]]))
        c.executemany("INSERT INTO listens(account_id, event_id, track_id, started_at_ms, listened_ms, content_hash) VALUES (?,?,?,?,?,?)",
                      [(account[e["owner"]], uid(e["id"]), track_ids[e["track"]["source_id"]], e["started_at"] * 1000,
                        int(e["listened_seconds"] * 1000), content_hash(e)) for e in events])
        for p in playlists:
            pid = c.execute("INSERT INTO playlists(public_id, account_id, name, revision, updated_at_ms) VALUES (?,?,?,1,0) RETURNING id",
                            (uid(p["id"]), account[p["owner"]], "list")).fetchone()[0]
            c.executemany("INSERT INTO playlist_entries VALUES (?,?,?,?)",
                          [(pid, i, uid(item["id"]), track_ids[item["track"]["source_id"]]) for i, item in enumerate(p["items"])])
        c.executemany("INSERT INTO jobs VALUES (?,?,?,?,?,?,?)",
                      [(uid(j["id"]), account[j["owner"]], j["kind"], j["state"], j["updated"], j["updated"], "{}") for j in jobs])
        c.executemany("INSERT INTO downloads VALUES (?,?,?,?,NULL,?)",
                      [(uid(j["id"]), account[j["owner"]], j["track"]["source_id"], track_ids[j["track"]["source_id"]],
                        j["updated"] if j["state"] == "done" else None) for j in jobs if j["kind"] == "download"])
    c.execute("ANALYZE")
    return c


def timed(fn, repeat=7):
    samples = []
    for _ in range(repeat):
        started = time.perf_counter()
        result = fn()
        samples.append((time.perf_counter() - started) * 1000)
    return round(statistics.median(samples), 2), result


def plan(c, sql, args=()):
    return [row[3] for row in c.execute("EXPLAIN QUERY PLAN " + sql, args)]


def run(listens):
    tracks, events, jobs, playlists = synthetic(listens)
    folder = Path(tempfile.mkdtemp(prefix="requiem-storage-"))
    started = time.perf_counter()
    old = old_layout(folder / "old.db", tracks, events, jobs, playlists)
    old_build = (time.perf_counter() - started) * 1000
    started = time.perf_counter()
    new = new_layout(folder / "new.db", tracks, events, jobs, playlists)
    new_build = (time.perf_counter() - started) * 1000
    for c in (old, new):
        c.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    month = NOW_MS - 30 * DAY_MS
    results = {}

    def old_recent():
        rows = old.execute("SELECT payload FROM play_events WHERE owner=? ORDER BY created DESC LIMIT 50", ("u-ana",)).fetchall()
        return [json.loads(r[0])["track"]["title"] for r in rows]

    def new_recent():
        return [r[0] for r in new.execute(
            "SELECT t.title FROM listens l JOIN tracks t ON t.id = l.track_id WHERE l.account_id = 1 "
            "ORDER BY l.started_at_ms DESC LIMIT 50")]

    def old_month_by_artist():
        counts = Counter()
        for (payload,) in old.execute("SELECT coalesce(canonical,payload) FROM play_events WHERE owner=? AND created>=?",
                                      ("u-ana", month // 1000)):
            counts[json.loads(payload)["track"]["artist"]] += 1
        return counts.most_common(10)

    def new_month_by_artist():
        return new.execute(
            "SELECT a.name, count(*) n FROM listens l JOIN track_artists ta ON ta.track_id = l.track_id AND ta.position = 0 "
            "JOIN artists a ON a.id = ta.artist_id WHERE l.account_id = 1 AND l.started_at_ms >= ? "
            "GROUP BY a.id ORDER BY n DESC LIMIT 10", (month,)).fetchall()

    def old_profile():
        counts = Counter()
        for (payload,) in old.execute("SELECT coalesce(canonical,payload) FROM play_events WHERE owner=? ORDER BY created DESC LIMIT 5000", ("u-ana",)):
            counts[json.loads(payload)["track"]["artist"]] += 1
        return counts.most_common(20)

    def new_profile():
        return new.execute(
            "SELECT ta.artist_id, count(*) n FROM (SELECT track_id FROM listens WHERE account_id = 1 "
            "ORDER BY started_at_ms DESC LIMIT 5000) r JOIN track_artists ta ON ta.track_id = r.track_id AND ta.position = 0 "
            "GROUP BY ta.artist_id ORDER BY n DESC LIMIT 20").fetchall()

    def old_suggestions():
        # 0.X must decode every list to pick a few tracks not heard this month.
        heard = {json.loads(p)["track"]["source_id"] for (p,) in old.execute(
            "SELECT payload FROM play_events WHERE owner=? AND created>=?", ("u-ana", month // 1000))}
        picked = []
        for (items,) in old.execute("SELECT items FROM playlists WHERE owner=?", ("u-ana",)):
            for item in json.loads(items):
                if item["track"]["source_id"] not in heard:
                    picked.append(item["track"]["source_id"])
        return picked[:10]

    def new_suggestions():
        return new.execute(
            "SELECT DISTINCT e.track_id FROM playlist_entries e JOIN playlists p ON p.id = e.playlist_id "
            "WHERE p.account_id = 1 AND NOT EXISTS (SELECT 1 FROM listens l WHERE l.account_id = 1 "
            "AND l.track_id = e.track_id AND l.started_at_ms >= ?) LIMIT 10", (month,)).fetchall()

    def old_jobs():
        return old.execute("SELECT id FROM downloads WHERE username=? ORDER BY started_at DESC LIMIT 50", ("nd:u-ana",)).fetchall()

    def new_jobs():
        return new.execute("SELECT id FROM jobs WHERE account_id=1 AND kind='download' ORDER BY updated_at_ms DESC LIMIT 50").fetchall()

    def old_duplicate():
        return old.execute("SELECT payload FROM play_events WHERE owner=? AND id=?", ("u-ana", events[1]["id"])).fetchone()

    def new_duplicate():
        return new.execute("SELECT content_hash FROM listens WHERE account_id=1 AND event_id=?", (uid(events[1]["id"]),)).fetchone()

    def old_any():
        return old.execute("SELECT 1 FROM play_events WHERE owner=? LIMIT 1", ("u-bruno",)).fetchone()

    def new_any():
        return new.execute("SELECT 1 FROM listens WHERE account_id=2 LIMIT 1").fetchone()

    for name, a, b in [("recent50", old_recent, new_recent), ("monthByArtist", old_month_by_artist, new_month_by_artist),
                       ("profile5000", old_profile, new_profile), ("suggestionsFromPlaylists", old_suggestions, new_suggestions),
                       ("downloads50", old_jobs, new_jobs), ("duplicateCheck", old_duplicate, new_duplicate),
                       ("hasAnyListen", old_any, new_any)]:
        results[name] = {"oldMs": timed(a)[0], "newMs": timed(b)[0]}

    def insert_new(i):
        e = {**events[i], "id": str(uuid.uuid4())}
        with new:
            new.execute("INSERT INTO listens(account_id, event_id, track_id, started_at_ms, listened_ms, content_hash) "
                        "VALUES (1, ?, (SELECT id FROM tracks WHERE source=? AND source_id=?), ?, ?, ?)",
                        (uid(e["id"]), e["track"]["source"], e["track"]["source_id"], e["started_at"] * 1000,
                         int(e["listened_seconds"] * 1000), content_hash(e)))

    def insert_old(i):
        e = {**events[i], "id": str(uuid.uuid4())}
        with old:
            old.execute("INSERT INTO play_events VALUES (?,?,?,?,NULL)",
                        ("u-ana", e["id"], json.dumps({k: e[k] for k in ("id", "track", "started_at", "listened_seconds")}), e["started_at"]))

    for name, fn in (("insertOld", insert_old), ("insertNew", insert_new)):
        started = time.perf_counter()
        for i in range(500):
            fn(i)
        results[name] = {"msPerListen": round((time.perf_counter() - started) * 1000 / 500, 3)}

    for c in (old, new):
        c.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    sizes = {"oldBytes": os.path.getsize(folder / "old.db"), "newBytes": os.path.getsize(folder / "new.db")}
    by_object = {}
    try:
        by_object = dict(new.execute("SELECT name, sum(pgsize) FROM dbstat GROUP BY name ORDER BY 2 DESC LIMIT 12").fetchall())
    except sqlite3.OperationalError:
        pass
    plans = {
        "recent50": plan(new, "SELECT t.title FROM listens l JOIN tracks t ON t.id = l.track_id WHERE l.account_id = 1 ORDER BY l.started_at_ms DESC LIMIT 50"),
        "monthByArtist": plan(new, "SELECT ta.artist_id, count(*) FROM listens l JOIN track_artists ta ON ta.track_id = l.track_id AND ta.position = 0 WHERE l.account_id = 1 AND l.started_at_ms >= ? GROUP BY ta.artist_id", (month,)),
        "duplicateCheck": plan(new, "SELECT content_hash FROM listens WHERE account_id=1 AND event_id=?", (b"x",)),
        "suggestionsFromPlaylists": plan(new, "SELECT DISTINCT e.track_id FROM playlist_entries e JOIN playlists p ON p.id = e.playlist_id WHERE p.account_id = 1 AND NOT EXISTS (SELECT 1 FROM listens l WHERE l.account_id = 1 AND l.track_id = e.track_id AND l.started_at_ms >= ?) LIMIT 10", (month,)),
        "downloads50": plan(new, "SELECT id FROM jobs WHERE account_id=1 AND kind='download' ORDER BY updated_at_ms DESC LIMIT 50"),
        "oldRecent50": plan(old, "SELECT payload FROM play_events WHERE owner=? ORDER BY created DESC LIMIT 50", ("u-ana",)),
        "oldDownloads50": plan(old, "SELECT id FROM downloads WHERE username=? ORDER BY started_at DESC LIMIT 50", ("nd:u-ana",)),
    }
    return {"listens": listens, "jobs": len(jobs), "playlistEntries": sum(len(p["items"]) for p in playlists),
            "sqlite": sqlite3.sqlite_version, "buildMs": {"old": round(old_build), "new": round(new_build)},
            "queries": results, "sizes": sizes, "newObjects": by_object, "plans": plans}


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

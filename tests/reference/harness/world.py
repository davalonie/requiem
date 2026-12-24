"""The fictitious installation every reference scenario starts from (#74).

Everything is derived from fixed constants: the clock starts at ``EPOCH`` and
identifiers come from seeded generators, so two runs write identical data.
``seed_data_dir`` writes the 0.X layout (requiem.db, music.db, keys/managed).
The 1.0 runs start from the same folder, converted by ``requiem-convert`` (#90):

    python -m harness.world DATA_DIR
"""
from __future__ import annotations

import hashlib
import json
import secrets
import sqlite3
import sys
import uuid
from pathlib import Path

from .fake_navidrome import FakeNavidrome, Song, User

# 2026-12-01T12:00:00Z. Captures never depend on the real date.
EPOCH = 1796126400
DAY = 86400
SEED = 59074

PASSWORDS = {"ana": "ana-reference-pass", "bruno": "bruno-reference-pass", "carla": "carla-reference-pass",
             "dora": "dora-reference-pass"}

ACCOUNTS = [
    # username, Navidrome id, Requiem role, state. ana is the veteran administrator, bruno a new account,
    # carla signs in through OIDC, dora was disabled by an administrator.
    ("ana", "u-ana", "admin", "active", 1),
    ("bruno", "u-bruno", "user", "active", 2),
    ("carla", "u-carla", "user", "active", 2),
    ("dora", "u-dora", "user", "disabled", 2),
]


# The administrator a managed installation creates for scans and account management (MUSIC_NAVIDROME_ADMIN).
TECHNICAL = User("u-requiem-admin", "requiem-admin", "requiem-admin-reference-pass", admin=True, libraries=[])


def add_technical_admin(navidrome: FakeNavidrome, keys_dir: Path) -> None:
    """For scenarios that need it: the installer's password file and the matching Navidrome user."""
    (keys_dir / "navidrome-admin.password").write_text(TECHNICAL.password + "\n")
    navidrome.users[TECHNICAL.name] = TECHNICAL


def navidrome() -> FakeNavidrome:
    users = {name: User(ident, name, PASSWORDS[name], admin=(role == "admin"), libraries=[lib])
             for name, ident, role, _state, lib in ACCOUNTS}
    songs = [
        Song("s-a1", 1, "Brisa", "Faro Sur", "Costa", 200, 48_000, "ar-faro", "faro-brisa"),
        Song("s-a2", 1, "Marea", "Faro Sur", "Costa", 245, 52_000, "ar-faro", "faro-marea"),
        Song("s-a3", 1, "Intro", "Faro Sur", "Costa", 21, 6_000, "ar-faro", "faro-intro"),
        # The same stored recording linked into both libraries (#18): two ids, one content key.
        Song("s-sh1", 1, "Compartida", "Bruma Clara", "Puente", 230, 50_000, "ar-bruma", "bruma-compartida"),
        Song("s-sh2", 2, "Compartida", "Bruma Clara", "Puente", 230, 50_000, "ar-bruma", "bruma-compartida"),
        # Two library entries for one song: a duplicate the importer must not confuse.
        Song("s-b1", 2, "Niebla", "Niebla y Sal", "Puerto", 190, 41_000, "ar-niebla", "niebla-1"),
        Song("s-b2", 2, "Niebla", "Niebla y Sal", "Puerto", 190, 41_000, "ar-niebla", "niebla-1-copia"),
    ]
    return FakeNavidrome(users=users, libraries={1: "/music/ana", 2: "/music/shared"},
                         songs={s.id: s for s in songs})


class SeededIds:
    """uuid4 and secrets replacements: deterministic, still unique within a run."""

    def __init__(self, seed: int):
        import random
        self.random = random.Random(seed)

    def uuid4(self) -> uuid.UUID:
        return uuid.UUID(int=self.random.getrandbits(128), version=4)

    def token_bytes(self, n: int = 32) -> bytes:
        return self.random.getrandbits(8 * n).to_bytes(n, "big")


def track(source, source_id, title, artist, duration, album=""):
    return {"source": source, "source_id": source_id, "title": title, "artist": artist, "album": album,
            "duration": duration}


def history(ids: SeededIds) -> list[tuple[str, str, dict, int]]:
    """Forty plays for ana over sixty days; bruno has none (a new account)."""
    rows = []
    picks = [track("navidrome", "s-a1", "Brisa", "Faro Sur", 200, "Costa"),
             track("navidrome", "s-a2", "Marea", "Faro Sur", 245, "Costa"),
             track("navidrome", "s-sh1", "Compartida", "Bruma Clara", 230, "Puente"),
             track("youtube", "yt-ref-0001", "Remoto", "Ola Lenta", 210)]
    for n in range(40):
        started = EPOCH - (n * 36 + 7) * 3600
        t = picks[n % len(picks)]
        event = {"id": str(ids.uuid4()), "track": {**t, "recording_mbid": None, "artist_mbids": [], "isrc": None},
                 "started_at": started, "listened_seconds": float(t["duration"])}
        rows.append(("u-ana", event["id"], event, started + t["duration"]))
    return rows


def seed_data_dir(data_dir: Path, keys_dir: Path, ids: SeededIds) -> None:
    """Write the pre-existing 0.X state. Call with the 0.X modules imported and the clock at EPOCH."""
    import db
    from homelab import store
    from services.credentials import cipher

    keys_dir.mkdir(parents=True, exist_ok=True)
    (keys_dir / "managed").write_text("reference\n")
    db.init_db()
    store.init()
    with sqlite3.connect(db.DB_PATH) as c:
        # A download that was running when the previous process stopped.
        c.execute("INSERT INTO downloads (id, video_id, artist, title, album, source, status, started_at, username) "
                  "VALUES ('dl-half', 'yt-ref-0002', 'Ola Lenta', 'A medias', '', 'youtube', 'downloading', ?, 'nd:u-ana')",
                  (EPOCH - 600,))
        c.execute("INSERT INTO downloads (id, video_id, artist, title, album, source, status, started_at, completed_at, "
                  "file_path, file_size_bytes, username) VALUES ('dl-done', 'yt-ref-0003', 'Ola Lenta', 'Completa', "
                  "'', 'youtube', 'done', ?, ?, '/music/ana/Ola Lenta/Completa.m4a', 41000, 'nd:u-ana')",
                  (EPOCH - 5 * DAY, EPOCH - 5 * DAY + 40))
        # carla's link, with the Subsonic credential 0.X seals (services/oidc.py).
        salt = hashlib.sha256(b"reference:carla").hexdigest()[:12]
        credential = {"username": "carla", "salt": salt,
                      "token": hashlib.md5((PASSWORDS["carla"] + salt).encode()).hexdigest()}
        c.execute("INSERT INTO oidc_links (issuer, subject, user_id, credential) VALUES (?,?,?,?)",
                  ("https://id.reference.invalid/application/o/requiem/", "sub-carla", "u-carla",
                   cipher(db.DB_PATH.parent).encrypt(json.dumps(credential).encode()).decode()))
        c.execute("INSERT INTO music_preferences VALUES (?,?,?,?)",
                  ("u-ana", "track:youtube:yt-ref-0001", json.dumps({
                      "track": track("youtube", "yt-ref-0001", "Remoto", "Ola Lenta", 210),
                      "favorite": True, "rating": 4}), EPOCH - 3 * DAY))
    with store.connection(write=True) as c:
        for username, ident, role, state, lib in ACCOUNTS:
            c.execute("INSERT INTO accounts (username, user_id, role, state, library_id, aurral, created) "
                      "VALUES (?,?,?,?,?,'disabled',?)", (username, ident, role, state, lib, EPOCH - 90 * DAY))
        for owner, ident, event, created in history(ids):
            c.execute("INSERT INTO play_events (owner, id, payload, created) VALUES (?,?,?,?)",
                      (owner, ident, json.dumps(event, separators=(",", ":")), created))
        # A mixed playlist with the same recording at two positions and three sources.
        items = [{"id": str(ids.uuid4()), "track": {**t, "recording_mbid": None, "artist_mbids": [], "isrc": None}}
                 for t in (track("navidrome", "s-a1", "Brisa", "Faro Sur", 200, "Costa"),
                           track("youtube", "yt-ref-0001", "Remoto", "Ola Lenta", 210),
                           track("navidrome", "s-a1", "Brisa", "Faro Sur", 200, "Costa"))]
        c.execute("INSERT INTO playlists (id, owner, name, revision, items, updated) VALUES (?,?,?,?,?,?)",
                  ("6b1f0d5e-0000-4000-8000-00000000a001", "u-ana", "Mezcla de ana", 3,
                   json.dumps(items, separators=(",", ":")), EPOCH - 2 * DAY))


def main(argv: list[str]) -> int:
    """The 0.X folder as it is before 0.X starts, with the ids its first start would leave behind."""
    import os
    import time
    root = Path(__file__).resolve().parents[3]
    data_dir = Path(argv[0]).resolve()
    data_dir.mkdir(parents=True, exist_ok=True)
    os.environ["REQUIEM_DATA_DIR"] = str(data_dir)
    os.environ.pop("MUSIC_SECRET_KEY_FILE", None)
    # As harness/capture.py: 0.X takes some ids of the sequence when its modules load.
    ids = SeededIds(SEED)
    time.time, uuid.uuid4, secrets.token_bytes = lambda: float(EPOCH), ids.uuid4, ids.token_bytes
    sys.path.insert(0, str(root / "middleware"))
    seed_data_dir(data_dir, data_dir / "keys", ids)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

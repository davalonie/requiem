"""The databases of a beta install (#25): a clean install gets the current schema at once, a restart keeps the data
and still does its start-up chores, and a database from a newer Requiem is refused before anything is written."""
import hashlib
import sqlite3
import time

import pytest

import db
from homelab import store


@pytest.fixture
def data(tmp_path, monkeypatch):
    monkeypatch.setattr(db, "DB_PATH", tmp_path / "requiem.db")
    return tmp_path


def columns(path):
    with sqlite3.connect(path) as c:
        tables = [r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")]
        return {t: [(r[1], r[2], r[3], r[5]) for r in c.execute(f"PRAGMA table_info({t})")] for t in tables}


def version(path):
    with sqlite3.connect(path) as c:
        return c.execute("PRAGMA user_version").fetchone()[0]


def test_a_clean_install_creates_the_current_schema_without_replaying_migrations(data, monkeypatch):
    statements = []
    connect = sqlite3.connect

    def traced(*args, **kwargs):
        conn = connect(*args, **kwargs)
        conn.set_trace_callback(statements.append)
        return conn
    monkeypatch.setattr(sqlite3, "connect", traced)
    db.init_db()
    store.init()
    assert version(data / "requiem.db") == db.VERSION and version(data / "music.db") == store.VERSION
    assert not [s for s in statements if s.lstrip().upper().startswith("ALTER")]
    assert {"sessions", "downloads", "oidc_links"} <= set(columns(data / "requiem.db"))
    assert {"play_events", "accounts", "integration_accounts", "artist_identities"} <= set(columns(data / "music.db"))


def test_the_clean_schema_is_the_one_an_old_install_reaches_by_migrating(tmp_path, monkeypatch):
    clean, old = tmp_path / "clean", tmp_path / "old"
    clean.mkdir()
    old.mkdir()
    monkeypatch.setattr(db, "DB_PATH", clean / "requiem.db")
    db.init_db()
    store.init()
    # An install from before the schema had versions: the first sessions table and the music database at version 1.
    with sqlite3.connect(old / "requiem.db") as c:
        c.execute("CREATE TABLE sessions (id TEXT PRIMARY KEY, username TEXT NOT NULL, salt TEXT NOT NULL, "
                  "token TEXT NOT NULL, library_path TEXT, expires_at INTEGER NOT NULL)")
        c.execute("CREATE TABLE downloads (id TEXT PRIMARY KEY, video_id TEXT NOT NULL, artist TEXT NOT NULL, "
                  "title TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', error TEXT, file_path TEXT, "
                  "file_size_bytes INTEGER, started_at INTEGER NOT NULL, completed_at INTEGER, album TEXT, source TEXT)")
    with sqlite3.connect(old / "music.db") as c:
        c.executescript(store._SCHEMA + "PRAGMA user_version=1;")
    monkeypatch.setattr(db, "DB_PATH", old / "requiem.db")
    db.init_db()
    store.init()
    assert version(old / "requiem.db") == db.VERSION and version(old / "music.db") == store.VERSION
    migrated, fresh = columns(old / "music.db"), columns(clean / "music.db")
    assert migrated == fresh
    # Columns migrated with ALTER land at the end; the clean table names the same columns.
    migrated, fresh = columns(old / "requiem.db"), columns(clean / "requiem.db")
    assert set(migrated) == set(fresh)
    assert {t: sorted(c) for t, c in migrated.items()} == {t: sorted(c) for t, c in fresh.items()}


def test_a_restart_keeps_the_data_and_still_does_its_start_up_chores(data):
    db.init_db()
    store.init()
    now = int(time.time())
    live = db.create_session("ana", "s", "t", None, user_id="u1")
    with sqlite3.connect(data / "requiem.db") as c:
        c.execute("INSERT INTO sessions (id, username, salt, token, expires_at) VALUES ('old','bea','s','t',?)", (now - 1,))
        c.execute("INSERT INTO downloads (id, video_id, artist, title, status, started_at, username) "
                  "VALUES ('d1','v','A','T','downloading',?, 'ana')", (now,))
    with store.connection(write=True) as c:
        c.execute("INSERT INTO play_events VALUES ('u1','e1','{}',?,NULL)", (now,))
    db.init_db()
    store.init()
    assert db.get_session(live)["user_id"] == "u1"
    with sqlite3.connect(data / "requiem.db") as c:
        assert c.execute("SELECT count(*) FROM sessions WHERE id='old'").fetchone()[0] == 0
        assert c.execute("SELECT status, error FROM downloads").fetchone() == ("error", "interrupted by restart")
    with store.connection() as c:
        assert c.execute("SELECT count(*) FROM play_events").fetchone()[0] == 1


@pytest.mark.parametrize("name", ["requiem.db", "music.db"])
def test_a_database_from_a_newer_requiem_is_refused_before_writing_anything(data, name):
    db.init_db()
    store.init()
    with sqlite3.connect(data / name) as c:
        c.execute("PRAGMA user_version=99")
    before = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in data.glob("*.db")}
    with pytest.raises(RuntimeError) as refused:
        db.check_version()
        store.check_version()
    assert "Nothing has been written" in str(refused.value) and "runtime.kept" in str(refused.value)
    assert {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in data.glob("*.db")} == before


def test_checking_an_empty_folder_creates_nothing(data):
    db.check_version()
    store.check_version()
    assert list(data.iterdir()) == []

"""requiem_backup.py (#102) without Docker: what goes in, and what must never look like a good copy.

The whole walk, with the real services and the restoration, is `tools/release/stack_smoke.py --backup`."""
import io
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tarfile
from pathlib import Path
from types import SimpleNamespace

import pytest

sys.path.insert(0, str(Path(__file__).parent))
import requiem_backup as backup

VIDEO = "abcdefghijk"


def put(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


@pytest.fixture
def home(tmp_path, monkeypatch):
    """An installation as the container sees it: ana has five songs, and bruno one that ana shares with him."""
    root = tmp_path / "in"
    monkeypatch.setattr(backup, "IN", root)
    monkeypatch.setattr(backup, "OUT", tmp_path)
    monkeypatch.setattr(backup, "WORK", tmp_path / "work")
    monkeypatch.setattr(backup, "KEY", tmp_path / "key")
    monkeypatch.setenv("REQUIEM_PROJECT", "/srv/requiem")
    monkeypatch.delenv("COMPOSE_FILE", raising=False)
    (tmp_path / "work").mkdir()
    music = root / "music"
    (music / "shared").mkdir(parents=True)
    stored = put(music / f".store/youtube-{VIDEO}.m4a", b"from youtube")
    for name in ("ana/Ola/De fuera.m4a", "bruno/Ola/De fuera [1f].m4a"):
        (music / name).parent.mkdir(parents=True, exist_ok=True)
        os.link(stored, music / name)
    put(music / ".store/upload-1.mp3", b"uploaded")
    (music / "ana/Faro").mkdir()
    os.link(music / ".store/upload-1.mp3", music / "ana/Faro/Subida.mp3")
    put(music / "ana/Faro/Por su cuenta.flac", b"copied by hand")
    put(music / "ana/Faro/Autorizada.mp3", b"authorized")
    put(music / f".store/youtube-{'b' * 11}.m4a", b"what youtube gives")
    put(music / "ana/Ola/Cambiada.m4a", b"a better recording of the same name")
    put(music / ".store/.import-00", b"half")
    put(root / "project/compose.yaml", b"services: {}\n")
    put(root / "project/.env", b"MUSIC_PORT=8000\n")
    put(root / "project/secrets/oidc-client-secret", b"secret\n")
    put(root / "config/sources.json", b"{}")
    put(root / "keys/managed", b"")
    put(root / "data/credential.key", b"key").chmod(0o600)
    put(root / "data/cache.db", b"made again")
    put(root / "navidrome/cache/images/1", b"made again")
    put(root / "navidrome/artwork/playlist/1.jpg", b"uploaded cover")
    nd = sqlite3.connect(root / "navidrome/navidrome.db")
    nd.executescript("CREATE TABLE library (id INTEGER, path TEXT); INSERT INTO library VALUES (1,'/music/shared'),(2,'/music/ana'),(3,'/music/bruno');"
                     "CREATE TABLE media_file (id TEXT, path TEXT, title TEXT, artist TEXT, album TEXT, library_id INTEGER, missing INTEGER);")
    songs = [(2, "Ola/De fuera.m4a"), (2, "Faro/Subida.mp3"), (2, "Faro/Por su cuenta.flac"), (2, "Faro/Autorizada.mp3"), (2, "Ola/Cambiada.m4a"),
             (3, "Ola/De fuera [1f].m4a")]
    for n, (library, path) in enumerate(songs):
        nd.execute("INSERT INTO media_file VALUES (?,?,?,?,'',?,0)", (f"s{n}", path, Path(path).stem, Path(path).parts[0], library))
    nd.commit()
    nd.close()
    rq = sqlite3.connect(root / "data/requiem.db")
    rq.executescript("CREATE TABLE libraries (id INTEGER, navidrome_library_id INTEGER); INSERT INTO libraries VALUES (10,2),(11,3);"
                     "CREATE TABLE publication_intents (library_id INTEGER, source TEXT, path TEXT, created_at_ms INTEGER);")
    rq.executemany("INSERT INTO publication_intents VALUES (10,?,?,0)", [
        (f"youtube:{VIDEO}", "Ola/De fuera.m4a"), ("manual:1", "Faro/Subida.mp3"), ("authorized_http:x", "Faro/Autorizada.mp3"),
        (f"youtube:{'b' * 11}", "Ola/Cambiada.m4a")])
    rq.commit()
    rq.close()
    return root


class Output:
    def __init__(self):
        self.buffer = io.BytesIO()


def make(monkeypatch, everything=False, allow=False):
    out, before = Output(), sys.stdout
    monkeypatch.setattr(sys, "stdout", out)
    try:
        backup.copy(everything, allow)
    finally:
        monkeypatch.setattr(sys, "stdout", before)
    return out.buffer.getvalue()


def inside(data):
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        names = {m.name: m for m in tar}
        songs = {s["path"]: s for s in json.load(tar.extractfile("backup/songs.json"))["songs"]}
    return names, songs


def checked(monkeypatch, data):
    monkeypatch.setattr(sys, "stdin", SimpleNamespace(buffer=io.BytesIO(data)))
    backup.check()


def test_only_what_surely_comes_from_youtube_stays_out(home, monkeypatch, capsys):
    names, songs = inside(make(monkeypatch))
    out = {path for path, song in songs.items() if not song["included"]}
    # Bruno's has no record of its own, but it is the same file.
    assert out == {"ana/Ola/De fuera.m4a", "bruno/Ola/De fuera [1f].m4a"}
    assert {songs[path]["video"] for path in out} == {VIDEO}
    assert songs["ana/Ola/Cambiada.m4a"]["video"] is None, "another file under that name is not the one YouTube gives"
    music = {name.removeprefix("runtime/music/") for name, m in names.items() if name.startswith("runtime/music/") and not m.isdir()}
    assert music == {".store/upload-1.mp3", "ana/Faro/Subida.mp3", "ana/Faro/Por su cuenta.flac", "ana/Faro/Autorizada.mp3", "ana/Ola/Cambiada.m4a"}
    assert names["runtime/music/ana/Faro/Subida.mp3"].islnk(), "the stored song and the one of the library are one file"
    assert {"runtime/music/shared", "runtime/music/bruno", "runtime/keys/managed", "compose.yaml", ".env", "config/sources.json",
            "secrets/oidc-client-secret", "runtime/data/credential.key", "runtime/navidrome/artwork/playlist/1.jpg"} <= names.keys()
    assert not [n for n in names if "cache" in n or ".import-" in n]


def test_all_the_music_and_the_check(home, monkeypatch, capsys):
    data = make(monkeypatch, everything=True)
    names, songs = inside(data)
    assert all(song["included"] for song in songs.values()) and f"runtime/music/.store/youtube-{VIDEO}.m4a" in names
    checked(monkeypatch, data)
    assert "Canciones dentro: 6 " in capsys.readouterr().out


def test_a_file_copied_without_its_links_is_still_known(home, monkeypatch):
    """Music moved to another disk with a plain `cp` loses the hard links."""
    song = home / "music/ana/Ola/De fuera.m4a"
    content = song.read_bytes()
    song.unlink()
    song.write_bytes(content)
    assert not inside(make(monkeypatch))[1]["ana/Ola/De fuera.m4a"]["included"]


def test_songs_that_are_not_there_any_more_are_noted(home, monkeypatch, capsys):
    (home / "music/ana/Ola/De fuera.m4a").unlink()
    data = make(monkeypatch)
    song = inside(data)[1]["ana/Ola/De fuera.m4a"]
    assert (song["present"], song["included"], song["video"]) == (False, False, VIDEO)
    checked(monkeypatch, data)
    assert "Ya no estaban en la carpeta: 1" in capsys.readouterr().out


def test_an_empty_disk_stops_it(home, monkeypatch, capsys):
    shutil.rmtree(home / "music/ana")
    with pytest.raises(backup.Problem, match="5 canciones en music/ana, pero la carpeta está vacía"):
        make(monkeypatch)
    assert inside(make(monkeypatch, allow=True))[1]
    assert "AVISO" in capsys.readouterr().err


@pytest.mark.parametrize("name", ["data/requiem.db", "navidrome/navidrome.db"])
def test_a_damaged_database_stops_it(home, monkeypatch, name):
    path = home / name
    good = path.read_bytes()
    for bad in (good[: len(good) // 2], good[:4096] + b"\x5a" * 4096 + good[8192:], b"", b"something else" * 1000):
        path.write_bytes(bad)
        with pytest.raises(backup.Problem, match="está dañada"):
            make(monkeypatch)
    path.unlink()
    with pytest.raises(backup.Problem, match="Falta la base de datos"):
        make(monkeypatch)


@pytest.mark.parametrize("closed", [True, False])
def test_what_is_only_in_the_journal_goes_too(home, tmp_path, closed):
    """While its program writes, and after one that left the journal behind without its index."""
    path = home / "data/live.db"
    db = sqlite3.connect(path)
    db.execute("PRAGMA journal_mode=WAL")
    db.execute("PRAGMA wal_autocheckpoint=0")
    db.execute("CREATE TABLE t (x)")
    db.execute("INSERT INTO t VALUES (7)")
    db.commit()
    source = path
    if closed:
        source = home / "data/left.db"
        for end in ("", "-wal"):
            shutil.copy(f"{path}{end}", f"{source}{end}")
    target = backup.snapshot(source, tmp_path / "work/t.db", "prueba")
    assert sqlite3.connect(target).execute("SELECT x FROM t").fetchone() == (7,)
    assert not Path(f"{source}-shm").exists() if closed else True
    db.close()


def test_without_room_it_says_so(home, monkeypatch):
    monkeypatch.setattr(backup.shutil, "disk_usage", lambda p: SimpleNamespace(free=1000 if p == backup.OUT else 1 << 40))
    with pytest.raises(backup.Problem, match="No hay espacio donde va la copia"):
        make(monkeypatch)
    monkeypatch.setattr(backup.shutil, "disk_usage", lambda p: SimpleNamespace(free=1000))
    with pytest.raises(backup.Problem, match="disco de Docker"):
        make(monkeypatch)


def test_a_copy_that_is_not_whole_is_refused(home, monkeypatch):
    data = make(monkeypatch)
    for bad in (data[:-20], data[: len(data) // 2], b""):
        with pytest.raises(backup.Problem):
            checked(monkeypatch, bad)
    # Every file is compared with the list: one that changed, and one that is missing.
    for change in ("change", "drop"):
        out = io.BytesIO()
        with tarfile.open(fileobj=io.BytesIO(data)) as old, tarfile.open(fileobj=out, mode="w:gz") as new:
            for member in old:
                content = old.extractfile(member).read() if member.isreg() else None
                if member.name == "runtime/data/credential.key":
                    if change == "drop":
                        continue
                    content = b"yek"
                new.addfile(member, io.BytesIO(content) if content is not None else None)
        with pytest.raises(backup.Problem, match="no está completa"):
            checked(monkeypatch, out.getvalue())


def test_encrypted_it_opens_only_with_its_password(home, tmp_path):
    if not shutil.which("openssl"):
        pytest.skip("needs OpenSSL")
    key = tmp_path / "key"
    key.write_text("one\n")
    code = ("import sys; from pathlib import Path; sys.path.insert(0, sys.argv[1]); import requiem_backup as b; root = Path(sys.argv[2]); "
            "b.IN, b.OUT, b.WORK, b.KEY = root / 'in', root, root / 'work', root / 'key'; b.CIPHER[-1] = f'file:{b.KEY}'; "
            "sys.argv = ['x', sys.argv[3]]; sys.exit(b.main())")

    def run(action, **kwargs):
        return subprocess.run([sys.executable, "-c", code, str(Path(__file__).parent), str(tmp_path), action], capture_output=True, **kwargs)

    made = run("copy")
    assert made.returncode == 0 and made.stdout.startswith(b"Salted__"), made.stderr
    assert run("check", input=made.stdout).returncode == 0
    key.write_text("other\n")
    refused = run("check", input=made.stdout)
    assert refused.returncode == 1 and b"ERROR" in refused.stderr and b"Traceback" not in refused.stderr


def compose(**services):
    return {"services": services}


def volume(source, target, kind="bind"):
    return {"type": kind, "source": source, "target": target}


def test_the_folders_are_the_ones_compose_says(monkeypatch, capsys):
    config = compose(music={"volumes": [volume("/disk one/data", "/app/data"), volume("/disk one/cache", "/app/cache"), volume("songs", "/music", "volume"),
                                        volume('/mnt/a, "b"', "/music/shared"), volume("/k", "/keys")]},
                     navidrome={"volumes": [volume("/nd", "/data"), volume("songs", "/music", "volume")]})
    config["volumes"] = {"songs": {"name": "requiem_songs"}}
    config["secrets"] = {"oidc": {"file": "/elsewhere/secret"}}
    monkeypatch.setattr(sys, "stdin", io.StringIO(json.dumps(config)))
    backup.plan("/srv/requiem")
    said = capsys.readouterr()
    assert said.out.splitlines() == [
        "type=bind,source=/srv/requiem,target=/in/project,readonly", "type=bind,source=/disk one/data,target=/in/data,readonly",
        "type=volume,source=requiem_songs,target=/in/music,readonly", "type=bind,source=/k,target=/in/keys,readonly",
        "type=bind,source=/nd,target=/in/navidrome,readonly", 'type=bind,"source=/mnt/a, ""b""",target=/in/music/shared,readonly']
    assert "/elsewhere/secret" in said.err
    with pytest.raises(backup.Problem, match="no hay una instalación de Requiem"):
        backup.mounts(compose(web={}), "/srv/requiem")


def test_the_compose_files_in_use(tmp_path, monkeypatch):
    monkeypatch.setenv("REQUIEM_PROJECT", "/srv/requiem")
    monkeypatch.delenv("COMPOSE_FILE", raising=False)
    for name in ("compose.yaml", "compose.override.yaml", "compose.minimo.yaml", "extra/mine.yaml"):
        put(tmp_path / name, b"")
    assert backup.compose_files(tmp_path) == (["compose.yaml", "compose.override.yaml"], [])
    (tmp_path / ".env").write_text("# x\nCOMPOSE_FILE='compose.minimo.yaml:extra/mine.yaml:../other/compose.yaml'\n")
    assert backup.compose_files(tmp_path) == (["compose.minimo.yaml", "extra/mine.yaml"], ["/srv/other/compose.yaml"])
    monkeypatch.setenv("COMPOSE_FILE", "/srv/requiem/compose.yaml")
    assert backup.compose_files(tmp_path) == (["compose.yaml"], [])

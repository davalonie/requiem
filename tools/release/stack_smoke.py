"""The walks to do before publishing a beta (#24, #91), with the Compose file and the images that will be distributed.

In a throwaway project with its own folders and port, it never touches another installation:

- Install: from an empty folder, creates the first administrator (#19, #20), adds a second person from the panel and
  checks their library, records a listen of theirs and checks that the administrator's history stays empty (#22). Then
  it recreates everything over the same folders and checks again, and tries the three modes of the Python helper.
- Update (--update-from): does the same with the Compose file of a published 0.X, stops it, puts the new file in its
  place and checks that people, passwords, libraries, history, lists and favourites are there, that 0.X's data was not
  touched, and that going back to 0.X still works.
- Copy (--backup): with a song copied by hand, an MP3 uploaded from the panel and a song of YouTube, makes the copy of
  requiem-backup.sh while music plays and again with everything stopped, restores it in another empty folder, and
  checks that people sign in, keep their lists, favourites and history, and that what was inside plays.

Usage: python3 tools/release/stack_smoke.py --image requiem:local [--compose runtime/release/1.0.0/compose.yaml]
       python3 tools/release/stack_smoke.py --image requiem:local --update-from 0.9.1
       python3 tools/release/stack_smoke.py --image requiem:local --backup [--script runtime/release/1.0.0/requiem-backup.sh]
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# Ends the helper as a crash would, and waits until it is gone. Read from the standard input: as an argument, its own
# command line would name the helper too.
KILL = """
import os, signal, time
from pathlib import Path

def helper(process):
    try:
        return b'requiem_helper.py' in (process / 'cmdline').read_bytes()
    except OSError:
        return False

found = [p for p in Path('/proc').iterdir() if p.name.isdigit() and helper(p)]
for process in found:
    os.kill(int(process.name), signal.SIGKILL)
while any(map(helper, found)):
    time.sleep(.05)
"""
# What Requiem does with a song it downloads from YouTube (server/src/library/downloads.rs), without asking YouTube.
DOWNLOADED = """
import os, sqlite3, subprocess, sys
folder, video, title = sys.argv[1:]
stored, path = f'/music/.store/youtube-{video}.m4a', f'Ola Lenta/Ola Lenta - {title}.m4a'
subprocess.run(['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'sine=frequency=880:duration=30', '-metadata', f'title={title}',
                '-metadata', 'artist=Ola Lenta', '-c:a', 'aac', stored], check=True)
os.makedirs(f'/music/{folder}/Ola Lenta', exist_ok=True)
os.link(stored, f'/music/{folder}/{path}')
db = sqlite3.connect('/app/data/requiem.db', timeout=30)
db.execute("INSERT INTO publication_intents SELECT l.id, ?, ?, 0 FROM libraries l JOIN account_libraries a ON a.library_id = l.id "
           "JOIN accounts p ON p.id = a.account_id WHERE p.username = 'bea' AND a.access = 'owner'", (f'youtube:{video}', path))
assert db.total_changes == 1
db.commit()
"""
PASSWORDS = {"admin": "smoke-admin-1", "bea": "smoke-bea-12"}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Stack:
    def __init__(self, image):
        (ROOT / "runtime").mkdir(exist_ok=True)
        self.dir = Path(tempfile.mkdtemp(prefix="requiem-smoke-", dir=ROOT / "runtime"))
        self.port = free_port()
        self.project = "requiem-smoke-" + uuid.uuid4().hex[:8]
        self.image = image
        self.env = dict(os.environ)  # A failure before the first `use` is cleaned up as well.
        docker_config = os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config"))
        self.docker = ["docker", "--config", docker_config]
        self.compose = [*self.docker, "compose", "-p", self.project, "--project-directory", str(self.dir), "-f",
                        str(self.dir / "compose.yaml")]

    def use(self, compose, image):
        """The Compose file and the image of the next start."""
        (self.dir / "compose.yaml").write_text(compose)
        self.env = {**os.environ, "MUSIC_IMAGE": image, "MUSIC_PORT": str(self.port), "MUSIC_COOKIE_SECURE": "false",
                    "MUSIC_UID": str(os.getuid()), "MUSIC_GID": str(os.getgid())}
        self.env.pop("COMPOSE_FILE", None)

    def configure(self, **settings):
        """Starts Requiem again with these variables besides the ones of the Compose file."""
        extra = self.dir / "settings.yaml"
        extra.write_text(json.dumps({"services": {"music": {"environment": settings}}}))
        self.run("-f", str(extra), "up", "-d", "--no-build", "--no-deps", "--wait", "--wait-timeout", "120", "music")

    def helpers(self):
        """How many Python helpers run in Requiem's container."""
        return self.run("top", "music").count("requiem_helper.py")

    def run(self, *args, input=None):
        result = subprocess.run([*self.compose, *args], env=self.env, capture_output=True, text=True, input=input)
        if result.returncode:
            logs = subprocess.run([*self.compose, "logs", "--tail", "20"], env=self.env, capture_output=True, text=True)
            raise SystemExit(f"docker compose {' '.join(args)} failed:\n{result.stderr[-2000:]}\n{logs.stdout[-3000:]}")
        return result.stdout

    def up(self):
        self.run("up", "-d", "--no-build", "--wait", "--wait-timeout", "240")

    def call(self, path, body=None, session=None, method=None, headers=None):
        request = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method or ("POST" if body is not None else "GET"),
                                         data=json.dumps(body).encode() if body is not None else None,
                                         headers={"Content-Type": "application/json", **(headers or {}),
                                                  **({"X-Session-Id": session} if session else {})})
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return json.loads(response.read() or b"null")
        except urllib.error.HTTPError as exc:
            raise SystemExit(f"{path}: HTTP {exc.code} {exc.read()[:300]!r}") from None

    def login(self, username):
        return self.call("/api/login", {"username": username, "password": PASSWORDS[username]})["sessionId"]

    def destroy(self):
        subprocess.run([*self.compose, "down", "-v"], env=self.env, capture_output=True)
        # The init service made runtime/ as root: remove it with the same image, as root, inside the folder only.
        subprocess.run([*self.docker, "run", "--rm", "--network", "none", "--user", "0:0", "--entrypoint", "rm",
                        "-v", f"{self.dir}:/w", self.image, "-rf", "/w/runtime"], capture_output=True)
        shutil.rmtree(self.dir, ignore_errors=True)


def songs(stack, session):
    found = stack.call("/api/library/search3?query=&songCount=50", session=session)
    return found["subsonic-response"]["searchResult3"].get("song", [])


def plays(stack, session):
    return stack.call("/api/listening/summary?period=always", session=session)["count"]


def check(condition, message):
    if not condition:
        raise SystemExit("FAILED: " + message)
    print("ok ·", message, flush=True)


def fill(stack):
    """People, a song, a listen, a list and a favourite in a new installation. Returns bea's account."""
    check(stack.call("/api/setup") == {"needsAdmin": True}, "an empty installation asks for its administrator")
    admin = stack.call("/api/setup/admin", {"username": "admin", "password": PASSWORDS["admin"]})["sessionId"]
    check(stack.call("/api/me", session=admin)["admin"] is True, "the first person administers it")
    bea = stack.call("/api/admin/accounts", {"username": "bea", "password": PASSWORDS["bea"]}, session=admin)
    check(bool(bea["library_id"]), "the panel gives bea a library")
    # As the browser asks, without MUSIC_PUBLIC_ORIGIN: the origin is the address it opened.
    web = {"X-Music-Client": "web", "Origin": f"http://127.0.0.1:{stack.port}"}
    stack.call("/api/login", {"username": "bea", "password": PASSWORDS["bea"]}, headers=web)
    session = stack.login("bea")
    # A 60-second tone in bea's folder, written by the container as the installation's owner.
    stack.run("exec", "-T", "music", "ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=60",
              "-metadata", "title=Prueba de humo", "-metadata", "artist=Requiem", "-c:a", "aac",
              f"/music/{bea['user_id']}/prueba.m4a")
    stack.call("/api/rescan", {}, session=session)
    for _ in range(60):
        if songs(stack, session):
            break
        time.sleep(1)
    song = songs(stack, session)
    check([s["title"] for s in song] == ["Prueba de humo"], "bea sees the song of her library")
    check(songs(stack, admin) == [], "the administrator does not see bea's library")
    now = int(time.time())
    stack.call("/api/listening/events", {"id": str(uuid.uuid4()), "started_at": now - 70, "listened_seconds": 60, "track": {
        "source": "navidrome", "source_id": song[0]["id"], "title": "Prueba de humo", "artist": "Requiem", "duration": 60}},
        session=session)
    check(plays(stack, session) == 1 and plays(stack, admin) == 0, "the listen counts for bea and not for the administrator")
    video = {"source": "youtube", "source_id": "abcdefghijk", "title": "Fuera", "artist": "Otra"}
    own = {"source": "navidrome", "source_id": song[0]["id"], "title": "Prueba de humo", "artist": "Requiem"}
    stack.call("/api/mixed-playlists", {"name": "Humo", "revision": 0, "items": [
        {"id": str(uuid.uuid4()), "track": track} for track in (own, video)]}, session=session)
    stack.call("/api/track-preferences", {"track": video, "favorite": True}, session=session, method="PUT")
    return bea


def recheck(stack, bea, when):
    check(stack.call("/api/setup") == {"needsAdmin": False}, f"{when} it does not ask for an administrator again")
    admin, session = stack.login("admin"), stack.login("bea")
    me = stack.call("/api/me", session=session)
    check(me["userId"] == bea["user_id"] and stack.call("/api/me", session=admin)["admin"] is True,
          f"{when} both sign in with their password and keep who they are")
    check(len(songs(stack, session)) == 1 and songs(stack, admin) == [], f"{when} each person keeps their library")
    check(plays(stack, session) == 1 and plays(stack, admin) == 0, f"{when} each person keeps their history")
    lists = stack.call("/api/mixed-playlists", session=session)["playlists"]
    tracks = [i["track"]["title"] for p in lists for i in stack.call(f"/api/mixed-playlists/{p['id']}", session=session)["items"]]
    check([p["name"] for p in lists] == ["Humo"] and tracks == ["Prueba de humo", "Fuera"], f"{when} bea keeps her list")
    check("abcdefghijk" in json.dumps(stack.call("/api/track-preferences", session=session)), f"{when} bea keeps her favourite")


def contents(folder):
    return {str(p.relative_to(folder)): hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(folder.rglob("*")) if p.is_file()}


def install(stack, compose, image):
    stack.use(compose, image)
    stack.up()
    bea = fill(stack)
    stack.run("down")
    stack.up()
    recheck(stack, bea, "after recreating it")
    helper_modes(stack)


def becomes(stack, helpers, seconds):
    end = time.monotonic() + seconds
    while stack.helpers() != helpers:
        if time.monotonic() > end:
            return False
        time.sleep(.2)
    return True


def helper_modes(stack):
    """When the helper is there in each mode. It is asked for a search, and YouTube may well refuse to answer it."""
    answers = []

    def search():
        request = urllib.request.Request(f"http://127.0.0.1:{stack.port}/api/search", method="POST",
                                         data=json.dumps({"query": f"prueba {uuid.uuid4().hex[:6]}", "limit": 1}).encode(),
                                         headers={"Content-Type": "application/json", "X-Session-Id": session})
        try:
            with urllib.request.urlopen(request, timeout=90) as response:
                answers.append(response.status)
        except urllib.error.HTTPError as exc:
            answers.append(exc.code)

    # One session for all: it outlives each restart, and signing in too often is refused.
    session = stack.login("bea")
    search()
    check(answers == [200] and stack.helpers() == 0, "with YouTube off, as it comes, a search needs no helper")
    for mode, idle in (("ondemand", 60), ("idle", 4), ("persistent", 1)):
        stack.configure(MUSIC_YOUTUBE_CAPABILITIES="stream", REQUIEM_HELPER_MODE=mode,
                        REQUIEM_HELPER_IDLE_SECONDS=str(idle))
        rest = 1 if mode == "persistent" else 0
        check(becomes(stack, rest, 15), f"{mode}: {'the helper waits ready' if rest else 'no helper before it is needed'}")
        asking = threading.Thread(target=search)
        asking.start()
        check(becomes(stack, 1, 30), f"{mode}: a search has its helper")
        asking.join()
        check(answers and (answers[-1] == 200 or answers[-1] >= 500), f"{mode}: Requiem takes the search ({answers[-1:]})")
        if mode == "idle":
            check(stack.helpers() == 1, "idle: the helper stays for the next request")
        time.sleep(3 if mode == "persistent" else 0)
        check(becomes(stack, rest, 15), f"{mode}: {'it stays' if rest else 'it leaves by itself'}")
    stack.run("exec", "-T", "music", "python3", "-", input=KILL)
    check(becomes(stack, 1, 30), "persistent: it comes back after a crash")


def update(stack, compose, image, old):
    published = f"ghcr.io/davalonie/requiem:{old}"
    before = subprocess.run(["git", "show", f"v{old}:compose.yaml"], cwd=ROOT, check=True, capture_output=True, text=True).stdout
    stack.use(before, published)
    stack.up()
    bea = fill(stack)
    stack.run("down")
    data = stack.dir / "runtime/music-app"
    kept = contents(data)
    check("music.db" in kept, f"{old} is stopped and its data is in runtime/music-app")
    # The guide's copy. A newer Navidrome converts its database, and the one of before cannot read it again.
    navidrome, copied = stack.dir / "runtime/navidrome", stack.dir / "copy/navidrome"
    shutil.copytree(navidrome, copied)
    stack.use(compose, image)
    stack.up()
    print(stack.run("logs", "--no-log-prefix", "convert").strip())
    recheck(stack, bea, "after updating")
    check(contents(data) == kept, "the data of 0.X is as it was")
    left = stack.run("ps", "-a", "--format", "{{.Service}}").split()
    check(sorted(left) == ["convert", "init", "music", "navidrome"], "nothing is left of Aurral's containers")
    stack.run("down")
    stack.up()
    check("nothing to convert" in stack.run("logs", "--no-log-prefix", "convert"), "the next start converts nothing")
    recheck(stack, bea, "after starting again")
    stack.run("down")
    stack.use(before, published)
    for path in navidrome.iterdir():
        shutil.rmtree(path) if path.is_dir() else path.unlink()
    shutil.copytree(copied, navidrome, dirs_exist_ok=True)
    stack.up()
    recheck(stack, bea, f"going back to {old} with the copy of Navidrome's data")


def raw(stack, path, body=None, session=None, headers=None):
    request = urllib.request.Request(f"http://127.0.0.1:{stack.port}{path}", data=body,
                                     headers={**(headers or {}), "X-Session-Id": session or ""})
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


def sub(stack, session, verb, query=""):
    return stack.call(f"/api/library/{verb}?{query}", session=session)["subsonic-response"]


def upload(stack, session, title):
    """An MP3 of bea's for a song that an import did not find, through the panel's own requests."""
    content = f"Track Name,Artist Name(s),Album Name,Duration (ms)\n{title},Faro Sur,,40000\n"
    made = stack.call("/api/import/file", {"name": "A mano", "content": content}, session=session)["importId"]
    for _ in range(60):
        job = stack.call(f"/api/import/{made}", session=session)
        if job["status"] != "running":
            break
        time.sleep(.5)
    item = job["items"][0]
    stack.call(f"/api/import/{made}/decision", {"revision": job["revision"], "action": "skip", "index": 0,
                                               "itemRevision": item["choiceRevision"]}, session=session)
    entry = stack.call("/api/manual-inbox", session=session)["items"][0]
    tone = subprocess.run([*stack.compose, "exec", "-T", "music", "ffmpeg", "-v", "error", "-f", "lavfi", "-i",
                           "sine=frequency=660:duration=40", "-f", "mp3", "-"], env=stack.env, check=True, capture_output=True).stdout
    raw(stack, f"/api/manual-inbox/{entry['id']}/upload", tone, session, {"Content-Type": "audio/mpeg", "X-Item-Revision": str(entry["revision"])})


def copy(stack, script, *options):
    """The copy, as the person or cron runs it: (its path or None, everything it said)."""
    env = {**stack.env, "COMPOSE_PROJECT_NAME": stack.project, "DOCKER_CONFIG": stack.docker[2]}
    result = subprocess.run([str(script), "--carpeta", str(stack.dir), *options], env=env, capture_output=True, text=True,
                            stdin=subprocess.DEVNULL)
    said = result.stdout + result.stderr
    found = re.search(r"Copia hecha y comprobada: (.+)", result.stdout)
    check((result.returncode == 0) == bool(found), f"the copy ends with {result.returncode}" + ("" if found else f": {said.strip().splitlines()[-2:]}"))
    return Path(found[1]) if found else None, said


def backup(stack, compose, image, script):
    stack.use(compose, image)
    stack.up()
    bea = fill(stack)
    session = stack.login("bea")
    upload(stack, session, "Subida a mano")
    stack.run("exec", "-T", "music", "python3", "-", str(bea["user_id"]), "abcdefghijk", "De fuera", input=DOWNLOADED)
    stack.call("/api/rescan", {}, session=session)
    ids = {}
    for _ in range(60):
        ids = {song["title"]: song["id"] for song in songs(stack, session)}
        if len(ids) == 3:
            break
        time.sleep(1)
    check(sorted(ids) == ["De fuera", "Prueba de humo", "Subida a mano"], "bea has a song copied by hand, one uploaded and one of YouTube")
    playlist = sub(stack, session, "createPlaylist", "name=Todas")["playlist"]["id"]
    for ident in ids.values():
        sub(stack, session, "updatePlaylist", f"playlistId={playlist}&songIdToAdd={ident}")
    sub(stack, session, "star", f"id={ids['De fuera']}")
    before = {title: hashlib.sha256(raw(stack, f"/api/stream/{ident}", session=session)).hexdigest() for title, ident in ids.items()}

    # While music plays. The server sends the end of a song at a fixed pace, so what counts is how soon it starts, and
    # that it does not take longer than without a copy.
    def hear():
        began = time.monotonic()
        request = urllib.request.Request(f"http://127.0.0.1:{stack.port}/api/stream/{ids['Prueba de humo']}", headers={"X-Session-Id": session})
        with urllib.request.urlopen(request, timeout=60) as song:
            song.read(1)
            first = time.monotonic() - began
            song.read()
        return first, time.monotonic() - began

    alone, heard, playing = hear()[1], [], True

    def listen(wait):
        time.sleep(wait)
        while playing:
            heard.append(hear())

    listeners = [threading.Thread(target=listen, args=(n / 20,)) for n in range(6)]
    for listener in listeners:
        listener.start()
    data = contents(stack.dir / "runtime/music")
    small, said = copy(stack, script)
    playing = False
    for listener in listeners:
        listener.join()
    starts, whole = max(first for first, _ in heard), max(total for _, total in heard)
    check(small and len(heard) >= 6 and starts < .5 and whole < alone + 1,
          f"music goes on meanwhile: {len(heard)} songs, the slowest starts in {starts:.2f} s and takes {whole:.1f} s ({alone:.1f} s without a copy)")
    check("Canciones dentro: 2 " in said and "volver a descargarlas: 1" in said and "Ocupa" in said, "it says what goes in and what does not")
    check(small.stat().st_mode & 0o777 == 0o600 and small.stat().st_uid == os.getuid(), "the copy is only for its owner")
    check(contents(stack.dir / "runtime/music") == data and [p.name for p in small.parent.iterdir()] == [small.name], "nothing is left nor changed")
    stack.run("stop")
    secret = stack.dir / "clave.txt"
    secret.write_text("una contraseña de prueba\n")
    whole, said = copy(stack, script, "--con-musica", "--cifrar", str(secret))
    check(whole and "Canciones dentro: 3 " in said, "stopped, encrypted and with all the music")
    opened = subprocess.run(f"openssl enc -d -aes-256-cbc -pbkdf2 -iter 600000 -pass file:{secret} -in {whole} | tar -tzf -", shell=True,
                            check=True, capture_output=True, text=True).stdout
    check("youtube-abcdefghijk.m4a" in opened, "OpenSSL and tar open it without Requiem")
    listens = []
    for made in (small, whole):
        opening = ["cat"] if made == small else ["openssl", "enc", "-d", "-aes-256-cbc", "-pbkdf2", "-iter", "600000", "-pass", f"file:{secret}"]
        with made.open("rb") as file, tempfile.TemporaryDirectory(dir=stack.dir) as folder:
            plain = subprocess.run(opening, stdin=file, check=True, capture_output=True).stdout
            subprocess.run(["tar", "-xzf", "-", "-C", folder, "runtime/data/requiem.db"], input=plain, check=True)
            db = sqlite3.connect(f"{folder}/runtime/data/requiem.db")
            listens.append(db.execute("SELECT count(*) FROM listens").fetchone()[0])
            db.close()
    check(listens == [1, 1], "both have the listen, which was still in the journal of the database")

    # Copies that must not look complete.
    folder, away = stack.dir / "runtime/music", stack.dir / "runtime/away"
    for name in (".store", str(bea["user_id"])):
        stack.run("run", "--rm", "--no-deps", "--user", "0:0", "-v", f"{folder.parent}:/r", "--entrypoint", "sh", "init", "-c",
                  f"mkdir -p /r/away && mv '/r/music/{name}' /r/away/")
    made, said = copy(stack, script)
    check(made is None and "¿Está montado el disco de la música?" in said, "without the disk of the music it stops")
    stack.run("run", "--rm", "--no-deps", "--user", "0:0", "-v", f"{folder.parent}:/r", "--entrypoint", "sh", "init", "-c",
              "mv /r/away/.store /r/away/* /r/music/ && rmdir /r/away")
    check(not away.exists() and contents(folder) == data, "the music is back")
    # Navidrome's: a stopped Requiem leaves its newest pages in the journal beside its own, and those would do.
    base = stack.dir / "runtime/navidrome/navidrome.db"
    good = base.read_bytes()
    base.write_bytes(good[:8192] + b"\x5a" * 8192 + good[16384:])
    made, said = copy(stack, script)
    base.write_bytes(good)
    check(made is None and "está dañada" in said, "with a damaged database it stops")
    check(sorted(p.name for p in small.parent.iterdir()) == sorted([small.name, whole.name]), "a copy that fails leaves nothing")

    restored = Stack(image)
    try:
        subprocess.run(["tar", "-xzf", str(small), "-C", str(restored.dir)], check=True)
        restored.use((restored.dir / "compose.yaml").read_text(), image)
        restored.up()
        session = restored.login("bea")
        for _ in range(30):
            left = {song["title"] for song in songs(restored, session)}
            if "De fuera" not in left:
                break
            time.sleep(1)
        check(restored.call("/api/me", session=session)["userId"] == bea["user_id"], "restored in an empty folder, bea signs in with her password")
        check(restored.call("/api/me", session=restored.login("admin"))["admin"] is True, "and the administrator too")
        check(plays(restored, session) == 1, "her history is there")
        check([p["name"] for p in restored.call("/api/mixed-playlists", session=session)["playlists"]] == ["Humo"]
              and "abcdefghijk" in json.dumps(restored.call("/api/track-preferences", session=session)), "her list and her favourite too")
        for title in ("Prueba de humo", "Subida a mano"):
            heard = raw(restored, f"/api/stream/{ids[title]}", session=session)
            check(len(heard) > 10000 and hashlib.sha256(heard).hexdigest() == before[title], f"«{title}» plays, with the same id and the same bytes")
        index = json.loads((restored.dir / "backup/songs.json").read_text())["songs"]
        noted = [s for s in index if not s["included"]]
        check([(s["title"], s["video"], s["path"]) for s in noted] == [("De fuera", "abcdefghijk", f"{bea['user_id']}/Ola Lenta/Ola Lenta - De fuera.m4a")],
              "the song of YouTube is noted with its video and its place")
        inodes = {p.stat().st_ino for p in (restored.dir / "runtime/music").rglob("*") if p.is_file() and p.stat().st_nlink > 1}
        check(len(inodes) == 1, "the uploaded song is still one file in two places")
        # Its download (#101) is that file again in that place: Navidrome knows it, with its playlist and its heart.
        restored.run("exec", "-T", "music", "mkdir", "-p", f"/music/{bea['user_id']}/Ola Lenta")
        shutil.copy(next((stack.dir / "runtime/music").glob("*/Ola Lenta/*.m4a")), restored.dir / f"runtime/music/{noted[0]['path']}")
        restored.call("/api/rescan", {}, session=session)
        for _ in range(30):
            entries = sub(restored, session, "getPlaylist", f"id={playlist}")["playlist"].get("entry", [])
            if len(entries) == 3:
                break
            time.sleep(1)
        check({e["id"] for e in entries} == set(ids.values()), "downloaded again, it is in its playlist with the same id")
        stars = [s["id"] for s in sub(restored, session, "getStarred2").get("starred2", {}).get("song", [])]
        check(stars == [ids["De fuera"]], "and among the favourites")
    finally:
        restored.destroy()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--image", required=True, help="The Requiem image that will be distributed")
    parser.add_argument("--compose", type=Path, default=ROOT / "compose.yaml", help="The compose.yaml that will be distributed")
    parser.add_argument("--update-from", metavar="VERSION", help="Also a published 0.X to update from, such as 0.9.1")
    parser.add_argument("--backup", action="store_true", help="The walk of the copy and its restoration")
    parser.add_argument("--script", type=Path, default=ROOT / "tools/backup/requiem-backup.sh", help="The requiem-backup.sh that will be distributed")
    parser.add_argument("--keep", action="store_true", help="Leave the project in place, to look into a failure")
    args = parser.parse_args()
    compose = args.compose.resolve(strict=True).read_text()
    stack = Stack(args.image)
    try:
        if args.update_from:
            update(stack, compose, args.image, args.update_from)
        elif args.backup:
            backup(stack, compose, args.image, args.script.resolve(strict=True))
        else:
            install(stack, compose, args.image)
        print(f"Complete walk with {args.image}.")
    finally:
        if args.keep:
            print(f"Project kept: {stack.project} in {stack.dir} (port {stack.port}).")
        else:
            stack.destroy()


if __name__ == "__main__":
    main()

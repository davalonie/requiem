"""The walks to do before publishing a beta (#24, #91), with the Compose file and the images that will be distributed.

In a throwaway project with its own folders and port, it never touches another installation:

- Install: from an empty folder, creates the first administrator (#19, #20), adds a second person from the panel and
  checks their library, records a listen of theirs and checks that the administrator's history stays empty (#22). Then
  it recreates everything over the same folders and checks again, and tries the three modes of the Python helper.
- Update (--update-from): does the same with the Compose file of a published 0.X, stops it, puts the new file in its
  place and checks that people, passwords, libraries, history, lists and favourites are there, that 0.X's data was not
  touched, and that going back to 0.X still works.

Usage: python3 tools/release/stack_smoke.py --image requiem:local [--compose runtime/release/1.0.0/compose.yaml]
       python3 tools/release/stack_smoke.py --image requiem:local --update-from 0.9.1
"""
import argparse
import hashlib
import json
import os
import shutil
import socket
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
    stack.up()
    recheck(stack, bea, f"going back to {old}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--image", required=True, help="The Requiem image that will be distributed")
    parser.add_argument("--compose", type=Path, default=ROOT / "compose.yaml", help="The compose.yaml that will be distributed")
    parser.add_argument("--update-from", metavar="VERSION", help="Also a published 0.X to update from, such as 0.9.1")
    parser.add_argument("--keep", action="store_true", help="Leave the project in place, to look into a failure")
    args = parser.parse_args()
    compose = args.compose.resolve(strict=True).read_text()
    stack = Stack(args.image)
    try:
        if args.update_from:
            update(stack, compose, args.image, args.update_from)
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

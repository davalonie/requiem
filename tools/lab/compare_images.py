"""What 0.X and 1.0 cost, measured on the images people run (#92).

    DOCKER_CONFIG=... ../../.venv/bin/python compare_images.py --new requiem:local [--old 0.9.1] [--youtube]

It installs the published 0.X from its own Compose file in a throwaway project, with fictitious songs the size of real
ones and two people: bea, with years of invented listens, and admin, who has none. It measures it, updates it to the
new image, whose first start converts those same data, and measures it again. Same music, same Navidrome, same
people, same requests, one version at a time.

Memory is read from the container's control group, on the host: `anon` is what the programs ask for and only they can
give back; `file` is the system's copy of files, which it takes back when it needs room; `kernel` is what the system
spends on them. PSS is each process's own memory plus its part of what it shares. Resident memory (RSS) mixes them,
so it is not used. CPU is the group's time.

Songs from outside come from a loopback server, as an administrator-authorised source. `--youtube` adds one search and
one song from the real YouTube on each side, which is what starts yt-dlp: a few requests, not a load test.
"""
from __future__ import annotations

import argparse
import http.server
import json
import random
import sqlite3
import statistics
import subprocess
import sys
import threading
import time
import urllib.request
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/release"))
import stack_smoke as smoke

MIB = 2 ** 20
SONGS, LISTENS, BATCHES = 12, 20_000, (1, 3, 5, 10)
LISTEN_SECONDS = 5   # of each song in a batch: it covers the start and the steady pace


class Media(http.server.BaseHTTPRequestHandler):
    """The authorised source: whole songs and ranges."""
    protocol_version = "HTTP/1.1"
    song = b""

    def log_message(self, *args):
        pass

    def do_GET(self):
        size, asked = len(self.song), self.headers.get("range")
        start, _, end = (asked or "bytes=0-").removeprefix("bytes=").partition("-")
        start, end = int(start), min(int(end or size - 1), size - 1)
        self.send_response(206 if asked else 200)
        self.send_header("content-type", "audio/mp4")
        self.send_header("accept-ranges", "bytes")
        self.send_header("content-length", str(end - start + 1))
        if asked:
            self.send_header("content-range", f"bytes {start}-{end}/{size}")
        self.end_headers()
        try:
            self.wfile.write(self.song[start:end + 1])
        except OSError:
            self.close_connection = True   # the server stopped reading: somebody stopped listening


class Sources(http.server.ThreadingHTTPServer):
    def handle_error(self, request, client_address):
        pass   # a connection dropped by whoever stopped listening is not an error here


class Group:
    """One container's control group, read from the host."""

    def __init__(self, docker, container):
        pid = subprocess.run([*docker, "inspect", "-f", "{{.State.Pid}}", container], capture_output=True, text=True, check=True).stdout.strip()
        self.path = Path("/sys/fs/cgroup") / Path(f"/proc/{pid}/cgroup").read_text().strip().partition("::/")[2]

    def memory(self):
        stat = dict(line.split() for line in (self.path / "memory.stat").read_text().splitlines())
        return {"anon": int(stat["anon"]) / MIB, "file": int(stat["file"]) / MIB, "kernel": int(stat["kernel"]) / MIB,
                "total": int((self.path / "memory.current").read_text()) / MIB}

    def cpu(self):
        return int((self.path / "cpu.stat").read_text().split()[1]) / 1e6

    def processes(self):
        """Name and PSS (MiB) of each one."""
        found = []
        for pid in (self.path / "cgroup.procs").read_text().split():
            try:
                name = Path(f"/proc/{pid}/cmdline").read_bytes().replace(b"\0", b" ").decode().strip()
                pss = next(li for li in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines() if li.startswith("Pss:"))
                found.append((name[:70], round(int(pss.split()[1]) / 1024, 1)))
            except (OSError, StopIteration):
                continue
        return found


class Watch:
    """Peaks of a piece of work, its CPU, and how many processes there were."""

    def __init__(self, group):
        self.group, self.stop = group, threading.Event()

    def __enter__(self):
        self.peak, self.most = self.group.memory(), 0
        self.before, self.cpu = dict(self.peak), self.group.cpu()
        self.thread = threading.Thread(target=self._run)
        self.thread.start()
        return self

    def _run(self):
        while not self.stop.wait(0.05):
            for name, value in self.group.memory().items():
                self.peak[name] = max(self.peak[name], value)
            self.most = max(self.most, len((self.group.path / "cgroup.procs").read_text().split()))

    def __exit__(self, *error):
        self.stop.set()
        self.thread.join()
        self.result = {"anon_before": round(self.before["anon"], 1), "anon_peak": round(self.peak["anon"], 1),
                       "file_peak": round(self.peak["file"], 1), "kernel_peak": round(self.peak["kernel"], 1),
                       "cpu_s": round(self.group.cpu() - self.cpu, 2), "processes": self.most}


def middle(values):
    return round(statistics.median(values) * 1000, 1)


class Side:
    def __init__(self, stack, name):
        self.stack, self.name = stack, name
        self.base = f"http://127.0.0.1:{stack.port}"
        self.group = Group(stack.docker, stack.run("ps", "-q", "music").strip())
        self.report = {"version": name}

    def open(self, path, session, **headers):
        request = urllib.request.Request(self.base + path, headers={"X-Session-Id": session, **headers})
        return urllib.request.urlopen(request, timeout=60)

    def ask(self, path, session, body=None):
        started = time.monotonic()
        self.stack.call(path, body, session=session)
        return time.monotonic() - started

    def listen(self, path, session, seconds, **headers):
        """Seconds to the first bytes, and the longest wait for the next ones."""
        started = time.monotonic()
        with self.open(path, session, **headers) as song:
            song.read(16384)
            first = last = time.monotonic()
            pause = 0.0
            while time.monotonic() - started < seconds and song.read(16384):
                now = time.monotonic()
                pause, last = max(pause, now - last), now
        return first - started, pause

    def rest(self, seconds=6):
        time.sleep(4)
        cpu = self.group.cpu()
        time.sleep(seconds)
        memory = {k: round(v, 1) for k, v in self.group.memory().items()}
        return {**memory, "cpu_per_minute_s": round((self.group.cpu() - cpu) * 60 / seconds, 3), "processes": self.group.processes()}

    def play(self, paths, session):
        """Batches of people starting a song at the same time: each a different one."""
        found = {}
        for size in BATCHES:
            with Watch(self.group) as watch, ThreadPoolExecutor(size) as pool:
                heard = list(pool.map(lambda n: self.listen(paths[n % len(paths)], session, LISTEN_SECONDS), range(size)))
            found[size] = {"first_ms": middle([h[0] for h in heard]), "worst_first_ms": round(max(h[0] for h in heard) * 1000, 1),
                           "longest_pause_ms": round(max(h[1] for h in heard) * 1000), **watch.result}
        return found

    def seeks(self, path, session, size, times=20):
        spots = random.Random(7)
        waits = []
        for _ in range(times):
            start = spots.randrange(size - 200_000)
            waits.append(self.listen(path, session, 0, Range=f"bytes={start}-")[0])
        return {"median_ms": middle(waits), "worst_ms": round(max(waits) * 1000, 1)}


def cold_start(stack, path, session):
    """From starting the stopped container to its first answer, and to the first bytes of a song nobody asked yet."""
    stack.run("stop", "music")
    started = time.monotonic()
    stack.run("start", "music")
    while True:
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{stack.port}/", timeout=2).read()
            break
        except OSError:
            time.sleep(0.05)
    ready = time.monotonic() - started
    side = Side(stack, "")
    return {"ready_s": round(ready, 1), "first_song_ms": round(side.listen(path, session, 0)[0] * 1000, 1)}


def import_known(side, session, tracks):
    """The owner's export (CSV, with durations) of a playlist whose songs are all in the library: no provider is asked."""
    with Watch(side.group) as watch:
        started = time.monotonic()
        job = side.stack.call("/api/import/file", {"name": "Medida", "content": "\n".join(["Track Name,Artist Name(s),Album Name,Duration (ms)", *tracks])}, session=session)
        ident, job = job["importId"], {"status": "running"}
        while job["status"] not in ("done", "error"):
            time.sleep(0.02)
            job = side.stack.call(f"/api/import/{ident}", session=session)
        took = time.monotonic() - started
    found = sum(item["outcome"] == "existing" for item in job["items"])
    return {"songs": len(tracks), "in_the_library": found, "ms": round(took * 1000), **watch.result}


def invented_listens(data, times):
    """Repeats the real listens that bea sent through the API, over the last three years."""
    with sqlite3.connect(data / "music.db") as db:
        rows = db.execute("SELECT owner,payload,canonical FROM play_events").fetchall()
        now, made = time.time(), []
        for n in range(times):
            owner, payload, canonical = rows[n % len(rows)]
            event = json.loads(payload)
            event["id"], event["started_at"] = str(uuid.uuid4()), int(now - 3600 - n * 4700)
            made.append((owner, event["id"], json.dumps(event), event["started_at"], canonical))
        db.executemany("INSERT INTO play_events(owner,id,payload,created,canonical) VALUES (?,?,?,?,?)", made)
        return db.execute("SELECT count(*) FROM play_events").fetchone()[0]


def make_song(folder, n):
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", f"anoisesrc=d=240:c=pink:a=0.25:seed={n}",
                    "-metadata", f"title=Tema {n}", "-metadata", f"artist=Artista {n % 4}", "-metadata", f"album=Disco {n % 4}",
                    "-ac", "2", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart", str(folder / f"tema-{n}.m4a")], check=True)


def measure(stack, name, youtube):
    side = Side(stack, name)
    bea, admin = stack.login("bea"), stack.login("admin")
    report = side.report
    report["at_rest"] = side.rest()
    songs = [s["id"] for s in smoke.songs(stack, bea) if s["title"].startswith("Tema ")]   # not the short one of the walk
    size = (stack.dir / "tema-0.m4a").stat().st_size
    local = [f"/api/stream/{s}" for s in songs]
    report["cold_start"] = cold_start(stack, local[-1], bea)
    side.group = Group(stack.docker, stack.run("ps", "-q", "music").strip())
    side.listen(local[0], bea, 0)   # the first request of all opens connections
    report["library_song"] = side.play(local, bea)
    report["library_seek"] = side.seeks(local[0], bea, size)
    # The data-saving copy: made for the first person who asks, and kept. A song of its own for each version: 1.0
    # finds the copies 0.X left.
    saved = local[1 if name != "1.0" else 2]
    with Watch(side.group) as watch:
        made, kept = (side.listen(saved, bea, 0, **{"X-Requiem-Variante": "ahorro"})[0] for _ in range(2))
    report["saving_copy"] = {"made_ms": round(made * 1000), "kept_ms": round(kept * 1000, 1), **watch.result}
    with Watch(side.group) as watch:
        for path, session in (("/api/listening/summary?period=week", bea), ("/api/listening/summary?period=always", bea),
                              ("/api/listening/summary?period=always", admin), ("/api/home/playlists", bea),
                              ("/api/library/search3?query=tema&songCount=20", bea), ("/api/mixed-playlists", bea)):
            who = "veteran" if session == bea else "new"
            report.setdefault("requests_ms", {})[f"{path.removeprefix('/api/')} ({who})"] = middle([side.ask(path, session) for _ in range(5)])
    report["requests"] = watch.result
    waits = []
    for _ in range(3):
        time.sleep(21)   # Navidrome allows five sign-ins every twenty seconds, and 0.X spends more than one in each
        with Watch(side.group) as watch:
            waits.append(side.ask("/api/login", None, {"username": "bea", "password": smoke.PASSWORDS["bea"]}))
    report["sign_in_ms"], report["sign_in"] = middle(waits), watch.result
    report["import_known"] = import_known(side, bea, [f"Tema {n},Artista {n % 4},Disco {n % 4},240000" for n in range(SONGS)])
    outside = [f"/api/external/s{n}" for n in range(SONGS)]
    report["outside_song"] = side.play(outside, bea)
    time.sleep(2)
    report["outside_seek"] = side.seeks(outside[0], bea, size)
    if youtube:
        with Watch(side.group) as watch:
            started = time.monotonic()
            answer = stack.call("/api/search", {"query": "vetusta morla copenhague", "source": "youtube_music"}, session=bea)
            searched = time.monotonic() - started
            video = answer["songs"][0].get("videoId") or answer["songs"][0]["id"]
            first, pause = side.listen(f"/api/preview/{video}", bea, LISTEN_SECONDS)
        report["youtube"] = {"search_ms": round(searched * 1000), "first_ms": round(first * 1000), "longest_pause_ms": round(pause * 1000),
                             **watch.result, "processes_then": side.group.processes()}
        time.sleep(62)   # the helper's minute without work
    report["at_rest_after"] = side.rest()
    others = {}
    for service in stack.run("ps", "--services").split():
        if service != "music":
            others[service] = round(Group(stack.docker, stack.run("ps", "-q", service).strip()).memory()["anon"], 1)
    report["other_services_anon"] = others
    started = time.monotonic()
    with side.open(local[0], bea) as song:
        song.read(1000)
        stack.run("stop", "music")
        report["stop_while_playing_s"] = round(time.monotonic() - started, 1)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--new", required=True, help="The 1.0 image")
    parser.add_argument("--old", default="0.9.1", help="The published 0.X to compare with")
    parser.add_argument("--youtube", action="store_true", help="Also one search and one song from the real YouTube")
    parser.add_argument("--out", type=Path, help="Where to write the JSON report")
    args = parser.parse_args()

    def compose(text):
        anchor = "      MUSIC_SOURCES_FILE:"
        assert text.count(anchor) == 1
        text = text.replace(anchor, '      MUSIC_ALLOW_HTTP_SOURCES: "true"\n' + anchor)
        return text.replace("      MUSIC_YOUTUBE_CAPABILITIES:\n", "      MUSIC_YOUTUBE_CAPABILITIES: ${MUSIC_YOUTUBE_CAPABILITIES:-}\n")

    stack = smoke.Stack(args.new)
    gateway = subprocess.run([*stack.docker, "network", "inspect", "bridge", "-f", "{{(index .IPAM.Config 0).Gateway}}"],
                             capture_output=True, text=True, check=True).stdout.strip()
    media = Sources((gateway, 0), Media)
    threading.Thread(target=media.serve_forever, daemon=True).start()
    capabilities = {"MUSIC_YOUTUBE_CAPABILITIES": "stream"} if args.youtube else {}
    try:
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(lambda n: make_song(stack.dir, n), range(SONGS)))
        Media.song = (stack.dir / "tema-0.m4a").read_bytes()
        (stack.dir / "config").mkdir()
        (stack.dir / "config/sources.json").write_text(json.dumps({f"authorized_http:s{n}": {
            "authorization": "fixture", "stream": True, "cache": True, "url": f"http://{gateway}:{media.server_port}/{n}",
            "metadata": {"artist": "Fuera", "title": f"Externa {n}"}} for n in range(SONGS)}))
        old = subprocess.run(["git", "show", f"v{args.old}:compose.yaml"], cwd=ROOT, check=True, capture_output=True, text=True).stdout
        stack.use(compose(old), f"ghcr.io/davalonie/requiem:{args.old}")
        stack.env.update(capabilities)
        stack.up()
        bea = smoke.fill(stack)
        library = stack.dir / "runtime/music" / bea["user_id"]
        for n in range(SONGS):
            (library / f"tema-{n}.m4a").write_bytes((stack.dir / f"tema-{n}.m4a").read_bytes())
        session = stack.login("bea")
        stack.call("/api/rescan", {}, session=session)
        for _ in range(60):
            if len(smoke.songs(stack, session)) > SONGS:
                break
            time.sleep(1)
        now = int(time.time())
        for n, song in enumerate(smoke.songs(stack, session)):
            stack.call("/api/listening/events", {"id": str(uuid.uuid4()), "started_at": now - 400 - n, "listened_seconds": 200, "track": {
                "source": "navidrome", "source_id": song["id"], "title": song["title"], "artist": song["artist"], "duration": 240}}, session=session)
        stack.run("stop", "music")
        kept = invented_listens(stack.dir / "runtime/music-app", LISTENS)
        stack.run("start", "music")
        time.sleep(12)
        report = {"listens": kept, "sides": [measure(stack, args.old, args.youtube)]}
        stack.run("down")
        stack.use(compose((ROOT / "compose.yaml").read_text()), args.new)
        stack.env.update(capabilities)
        started = time.monotonic()
        stack.up()
        report["first_start_with_conversion_s"] = round(time.monotonic() - started, 1)
        report["sides"].append(measure(stack, "1.0", args.youtube))
        text = json.dumps(report, indent=1, ensure_ascii=False)
        if args.out:
            args.out.write_text(text + "\n")
        print(text)
    finally:
        media.shutdown()
        stack.destroy()


if __name__ == "__main__":
    main()

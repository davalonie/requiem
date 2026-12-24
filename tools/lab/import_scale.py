"""Time imports of 100, 500 and 1,800 positions in 0.X and in 1.0 (#85), with made-up music.

    DOCKER_CONFIG=... ../../.venv/bin/python import_scale.py 0x|rust COUNT [path/to/requiem-server]

Both servers get the same list, the same answers and the same waits from `fake_provider.py`:
nothing reaches YouTube. Navidrome is a real 0.64.2, fresh for each run, behind a small proxy
that counts what it is asked. A run:

1. signs a person up and imports the tenth of the list that plays the part of their library;
2. imports the whole list. Meanwhile it reads the import as its screen does and starts a song of
   the library every second, to see whether listening still answers;
3. answers up to five of the questions, and imports the same list again: every file is there.

Prints one JSON line. Its data goes under runtime/lab, on disk: /tmp is often memory.
"""
from __future__ import annotations

import asyncio
import csv
import io
import json
import os
import re
import secrets
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from pathlib import Path

import httpx

import fake_provider
from import_bench import DOCKER, IMAGE, LAB, LABEL, PYTHON, ROOT, descendants, free_port, wait

REQUEST = re.compile(rb"^(?:GET|POST|PUT|DELETE) (?:/rest/|/api/|/auth/)?([\w./-]+)")
LIMIT_S = 5400


class Counted(threading.Thread):
    """A TCP proxy to Navidrome that counts the requests of each kind."""

    def __init__(self, target: int):
        super().__init__(daemon=True)
        self.target, self.port, self.seen = target, free_port(), Counter()

    def run(self):
        asyncio.run(self.serve())

    async def serve(self):
        async def pump(reader, writer, watch):
            try:
                while data := await reader.read(65536):
                    if watch and (found := REQUEST.match(data)):
                        self.seen[found[1].decode().removesuffix(".view")] += 1
                    writer.write(data)
                    await writer.drain()
            except (ConnectionError, asyncio.CancelledError):
                pass
            finally:
                writer.close()

        async def client(reader, writer):
            try:
                up_reader, up_writer = await asyncio.open_connection("127.0.0.1", self.target)
            except OSError:
                writer.close()
                return
            await asyncio.gather(pump(reader, up_writer, True), pump(up_reader, writer, False))

        async with await asyncio.start_server(client, "127.0.0.1", self.port) as server:
            await server.serve_forever()


def audio() -> Path:
    """One quiet file per length, prepared once."""
    folder = LAB / "fake-audio"
    folder.mkdir(parents=True, exist_ok=True)
    for seconds in {n + more for n in fake_provider.LENGTHS for more in fake_provider.OTHER.values()}:
        target = folder / f"{seconds}.m4a"
        if not target.exists():
            subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo",
                            "-t", str(seconds), "-c:a", "aac", "-b:a", "32k", str(target)], check=True)
    return folder


def export(positions: list[list]) -> str:
    out = io.StringIO()
    csv.writer(out).writerows([["Track Name", "Artist Name(s)", "Album Name", "Duration (ms)"], *positions])
    return out.getvalue()


def usage(pid: int, peaks: dict[int, int]) -> dict:
    """CPU and written bytes of a server and what it started; keeps the memory peak of each process."""
    cpu = written = 0
    for one in [pid, *descendants(pid)]:
        try:
            fields = Path(f"/proc/{one}/stat").read_text().rsplit(")", 1)[1].split()
            cpu += sum(int(v) for v in fields[11:15])
            written += int(re.search(r"^write_bytes: (\d+)", Path(f"/proc/{one}/io").read_text(), re.M)[1])
            peak = re.search(r"VmHWM:\s+(\d+)", Path(f"/proc/{one}/status").read_text())
            if peak:
                peaks[one] = max(peaks.get(one, 0), int(peak[1]))
        except (OSError, IndexError, TypeError):
            continue
    return {"cpu_s": cpu / os.sysconf("SC_CLK_TCK"), "written_mb": written / 1e6}


def spread(values: list[float]) -> dict:
    if len(values) < 2:
        return {"n": len(values)}
    cuts = statistics.quantiles(values, n=20, method="inclusive")
    return {"n": len(values), "p50_ms": round(cuts[9] * 1000), "p95_ms": round(cuts[18] * 1000),
            "max_ms": round(max(values) * 1000)}


class Bench:
    def __init__(self, app, session, pid, proxy, log):
        self.app, self.session, self.pid, self.proxy, self.log = app, session, pid, proxy, log
        self.listen = None
        self.peaks: dict[int, int] = {}

    def view(self, ident):
        answer = self.app.get(f"/api/import/{ident}", headers=self.session)
        answer.raise_for_status()
        return answer.json()

    def calls(self) -> Counter:
        return Counter(self.log.read_text().split("\n")[:-1])

    def follow(self, ident) -> tuple[dict, dict]:
        """Reads an import until it stops, listening to the library meanwhile."""
        begin, reads, plays, first, failed = time.monotonic(), [], [], {}, 0
        while True:
            t = time.monotonic()
            view = self.view(ident)
            reads.append(time.monotonic() - t)
            usage(self.pid, self.peaks)
            for name, value in (("first_ready_s", view.get("ready")), ("first_in_playlist_s", view.get("playlistId"))):
                if value and name not in first:
                    first[name] = round(time.monotonic() - begin, 1)
            if view["status"] != "running":
                break
            if time.monotonic() - begin > LIMIT_S:
                raise RuntimeError("the import did not stop in time")
            if self.listen:
                t = time.monotonic()
                try:
                    heard = self.app.get(f"/api/stream/{self.listen}", headers={**self.session, "range": "bytes=0-65535"})
                    failed += heard.status_code != 206
                except httpx.HTTPError:
                    failed += 1
                plays.append(time.monotonic() - t)
            time.sleep(max(0.05, 1 - (time.monotonic() - t)))
        return view, {**first, "screen": spread(reads), "listening": {**spread(plays), "failed": failed}}

    def bring(self, name: str, content: str) -> tuple[dict, dict]:
        before, asked, called = usage(self.pid, self.peaks), Counter(self.proxy.seen), self.calls()
        begin = time.monotonic()
        started = self.app.post("/api/import/file", headers=self.session, json={"name": name, "content": content})
        started.raise_for_status()
        view, seen = self.follow(started.json()["importId"])
        wall, after, now = time.monotonic() - begin, usage(self.pid, self.peaks), self.calls() - called
        asked = Counter(self.proxy.seen) - asked
        downloads = Counter({k: v for k, v in now.items() if k.startswith("download ")})
        return view, {
            "wall_s": round(wall, 1), **seen, "status": view["status"], "phase": view["phase"],
            "states": dict(Counter(f"{i['state']}/{i.get('reason')}" if i["state"] != "ready" else "ready" for i in view["items"])),
            "cpu_s": round(after["cpu_s"] - before["cpu_s"], 1),
            "written_mb": round(after["written_mb"] - before["written_mb"], 1),
            "searches": now["search"], "downloads": sum(downloads.values()), "songs_downloaded": len(downloads),
            "navidrome": sum(asked.values()), "scans": asked["startScan"], "navidrome_top": dict(asked.most_common(5)),
            "timings_s": {k: round(v, 1) for k, v in sorted(view.get("timings", {}).items())}}


def positions_right(view: dict, count: int) -> dict:
    """Repeated positions share a song, and each ready position holds the song asked for."""
    items = view["items"]
    song = [i.get("song_id") or i.get("songId") for i in items]
    pairs = [(n - 1, n) for n in range(count) if fake_provider.kind(n) == "repeated" and song[n] and song[n - 1]]
    known = {}
    clash = 0
    for n, ident in enumerate(song):
        if ident:
            clash += known.setdefault(ident, fake_provider.song(n)["n"]) != fake_provider.song(n)["n"]
    return {"repeated_shared": sum(song[a] == song[b] for a, b in pairs), "repeated": len(pairs), "wrong": clash}


def run(backend: str, count: int, binary: Path) -> dict:
    LAB.mkdir(parents=True, exist_ok=True)
    temp = Path(tempfile.mkdtemp(prefix=f"scale-{backend}-", dir=LAB)).resolve()
    music, nd_data, data, keys, web, work = (temp / n for n in ("music", "nd-data", "data", "keys", "web", "tmp"))
    for folder in (music, nd_data, data, keys, web, work):
        folder.mkdir(mode=0o700)
    log = temp / "calls"
    log.touch()
    technical = secrets.token_urlsafe(24)
    (keys / "managed").write_text("lab\n")
    (keys / "navidrome-admin.password").write_text(technical + "\n")
    container, nd_port, app_port = f"requiem-lab-import-{secrets.token_hex(4)}", free_port(), free_port()
    server = None
    try:
        subprocess.run([*DOCKER, "run", "-d", "--name", container, "--label", LABEL, "--log-driver", "none",
                        "--user", f"{os.getuid()}:{os.getgid()}", "-p", f"127.0.0.1:{nd_port}:4533",
                        "-v", f"{music}:{music}:ro", "-v", f"{nd_data}:/data",
                        "-e", f"ND_MUSICFOLDER={music}", "-e", "ND_DATAFOLDER=/data", "-e", "ND_LOGLEVEL=warn",
                        "-e", "ND_SCANNER_SCHEDULE=0", "-e", "ND_SCANNER_WATCHERWAIT=0",
                        "-e", "ND_LASTFM_ENABLED=false", "-e", "ND_LISTENBRAINZ_ENABLED=false",
                        "-e", "ND_ENABLEEXTERNALSERVICES=false", "-e", "ND_ENABLEINSIGHTSCOLLECTOR=false",
                        "--memory", "512m", IMAGE], check=True, stdout=subprocess.DEVNULL)
        if not wait(lambda: httpx.get(f"http://127.0.0.1:{nd_port}/ping", timeout=2).status_code == 200, 60):
            raise RuntimeError("Navidrome did not start")
        proxy = Counted(nd_port)
        proxy.start()
        nd = f"http://127.0.0.1:{proxy.port}"
        if not wait(lambda: httpx.get(f"{nd}/ping", timeout=2).status_code == 200, 10):
            raise RuntimeError("the counting proxy did not start")
        httpx.post(f"{nd}/auth/createAdmin", json={"username": "requiem-admin", "password": technical},
                   timeout=10).raise_for_status()
        env = {"PATH": os.environ["PATH"], "HOME": str(work), "TMPDIR": str(work), "MUSIC_DIR": str(music),
               "NAVIDROME_URL": nd + ("/" if backend == "rust" else ""), "MUSIC_KEYS_DIR": str(keys),
               "MUSIC_COOKIE_SECURE": "false", "MUSIC_PUBLIC_ORIGIN": f"http://127.0.0.1:{app_port}",
               "MUSIC_YOUTUBE_CAPABILITIES": "stream,persist", "MUSIC_FREE_SPACE_RESERVE_BYTES": "0",
               "REQUIEM_DATA_DIR": str(data)}
        fake = {"REQUIEM_FAKE_AUDIO": str(audio()), "REQUIEM_FAKE_LOG": str(log),
                **{k: v for k, v in os.environ.items() if k == "REQUIEM_FAKE_WAITS"}}
        if backend == "rust":
            # The helper starts with a clean environment: a launcher gives it the made-up provider.
            launcher = temp / "helper.py"
            launcher.write_text(
                "import os, runpy, sys\n"
                f"os.environ.update({ {**fake, 'REQUIEM_HELPER_EXTRA': 'fake_provider'}!r})\n"
                f"sys.path.insert(0, {str(ROOT / 'tools/lab')!r})\n"
                f"runpy.run_path({str(ROOT / 'server/helper/requiem_helper.py')!r}, run_name='__main__')\n")
            env.update({"MALLOC_ARENA_MAX": "2",  # as in the image
                        "REQUIEM_LISTEN": f"127.0.0.1:{app_port}", "REQUIEM_WEB_DIR": str(web),
                        "REQUIEM_HELPER_PYTHON": str(PYTHON), "REQUIEM_HELPER_SCRIPT": str(launcher)})
            command, cwd = [str(binary)], ROOT
        else:
            env.update({**fake, "MUSIC_CACHE_DIR": str(temp / "cache"), "REQUIEM_LOW_DIR": str(temp / "low")})
            command = [str(PYTHON), "-m", "uvicorn", "fake_provider:app", "--host", "127.0.0.1", "--port",
                       str(app_port), "--no-access-log"]
            cwd = ROOT / "tools/lab"
        with open(temp / "server.log", "wb") as errors:
            server = subprocess.Popen(command, cwd=cwd, env=env, stdout=errors, stderr=errors)
        app = httpx.Client(base_url=f"http://127.0.0.1:{app_port}", timeout=120)
        if not wait(lambda: app.get("/health").status_code == 200, 60):
            raise RuntimeError(f"{backend} did not start: " + (temp / "server.log").read_text()[-3000:])
        setup = app.post("/api/setup/admin", json={"username": "ana", "password": "ana-lab-password"})
        setup.raise_for_status()
        bench = Bench(app, {"x-session-id": setup.json()["sessionId"]}, server.pid, proxy, log)

        library, _ = bench.bring("Biblioteca", export(fake_provider.rows(count, "library")))
        have = [i.get("song_id") or i.get("songId") for i in library["items"]]
        if not all(have):
            raise RuntimeError("the library was not ready: " + json.dumps(library["items"][:2]))
        bench.listen = have[0]
        content = export(fake_provider.rows(count))
        view, cold = bench.bring("Lista", content)
        cold["positions"] = positions_right(view, count)
        cold["answered"] = answered = answer(bench, view)
        view, warm = bench.bring("Lista otra vez", content)
        warm["positions"] = positions_right(view, count)
        store = sum(f.stat().st_size for f in data.rglob("*") if f.is_file() and ".db" in f.name)
        return {"backend": backend, "count": count, "cold": cold, "warm": warm,
                "asked_again": warm["states"].get("review/ambiguous", 0) - (cold["states"].get("review/ambiguous", 0) - answered),
                "peak_mb": {"server": round(bench.peaks[server.pid] / 1024),
                            "with_children": round(sum(bench.peaks.values()) / 1024)},
                "databases_mb": round(store / 1e6, 1)}
    finally:
        if server is not None:
            server.send_signal(signal.SIGTERM)
            try:
                server.wait(15)
            except subprocess.TimeoutExpired:
                server.kill()
        subprocess.run([*DOCKER, "rm", "-f", container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        shutil.rmtree(temp, ignore_errors=True)


def answer(bench: Bench, view: dict) -> int:
    """Picks the first recording of up to five questions, one after another."""
    asked = [n for n, i in enumerate(view["items"]) if i["state"] == "review"][:5]
    for n in asked:
        view = bench.view(view["importId"])
        item = view["items"][n]
        reply = bench.app.post(f"/api/import/{view['importId']}/decision", headers=bench.session, json={
            "revision": view["revision"], "action": "confirm", "index": n, "itemRevision": item["choiceRevision"],
            "source_id": item["candidates"][0]["track"]["source_id"]})
        if reply.status_code >= 400:
            raise RuntimeError(f"choice refused: {reply.status_code} {reply.text[:300]}")
    if asked:
        view, _ = bench.follow(view["importId"])
    return sum(view["items"][n]["state"] == "ready" for n in asked)


if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in ("0x", "rust"):
        raise SystemExit(__doc__)
    server_binary = Path(sys.argv[3] if len(sys.argv) > 3 else ROOT / "target/release/requiem-server").resolve()
    print(json.dumps(run(sys.argv[1], int(sys.argv[2]), server_binary), ensure_ascii=False), flush=True)

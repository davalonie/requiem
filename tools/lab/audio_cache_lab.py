"""Memory and disk of the external-audio copies (#84), measured on the built server.

    cargo build --release --locked -p requiem-server
    ../../.venv/bin/python audio_cache_lab.py [path/to/requiem-server]

Everything is local and fictitious: the fake Navidrome of tests/reference and a loopback server
with made-up songs as an administrator-authorised source. Three people play twelve songs of 5 MB
each. For every setting it prints, in MiB:

- ``anon``: the server's private memory (RssAnon), at rest, at the peak and after emptying the copies;
- ``pages``: how much of the copies on disk the system keeps in memory (fincore). It is file
  memory: the system takes it back when something else needs it, and it is not the server's.

RSS alone would mix them, so it is not used.
"""
from __future__ import annotations

import http.server
import json
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests" / "reference"))
from harness import rust, world  # noqa: E402

MIB, SONG, SONGS = 1024 * 1024, 5 * 1024 * 1024, 12
PEOPLE = ("ana", "bruno", "carla")
SETTINGS = {
    "0.X limits, memory only": {"MUSIC_STREAM_BUFFER_MAX_BYTES": 160 * MIB, "MUSIC_STREAM_BUFFER_ACCOUNT_BYTES": 160 * MIB,
                                "MUSIC_CACHE_MAX_BYTES": 0},
    "32/8 MiB, memory only": {"MUSIC_CACHE_MAX_BYTES": 0},
    "32/8 MiB and disk": {},
    "nothing kept": {"MUSIC_STREAM_BUFFER_MAX_BYTES": 0, "MUSIC_CACHE_MAX_BYTES": 0},
}


class Media(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    requests = 0

    def log_message(self, *args):
        pass

    def do_GET(self):
        type(self).requests += 1
        start, _, end = self.headers.get("range", "bytes=0-").removeprefix("bytes=").partition("-")
        start, end = int(start), min(int(end or SONG - 1), SONG - 1)
        body = bytes([int(self.path.strip("/")) % 251]) * (end - start + 1)
        self.send_response(206)
        for name, value in {"content-type": "audio/mp4", "content-length": len(body),
                            "content-range": f"bytes {start}-{end}/{SONG}"}.items():
            self.send_header(name, str(value))
        self.end_headers()
        self.wfile.write(body)


def anon(pid: int) -> float:
    line = next(li for li in Path(f"/proc/{pid}/status").read_text().splitlines() if li.startswith("RssAnon"))
    return int(line.split()[1]) / 1024


def pages(folder: Path) -> float:
    files = [str(f) for f in folder.rglob("*") if f.is_file()]
    if not files:
        return 0.0
    out = subprocess.run(["fincore", "--bytes", "--noheadings", "--output", "RES", *files], check=True,
                         capture_output=True, text=True).stdout
    return sum(int(n) for n in out.split()) / MIB


def measure(binary: Path, settings: dict, media_port: int) -> dict:
    with tempfile.TemporaryDirectory(prefix=rust.guard.TEMP_PREFIX) as temp:
        root = Path(temp)
        navidrome = rust._Navidrome(world.navidrome())
        threading.Thread(target=navidrome.serve_forever, daemon=True).start()
        server = rust.Server(binary, root, f"http://127.0.0.1:{navidrome.server_port}/")
        for name in ("LD_PRELOAD", "FAKETIME_TIMESTAMP_FILE", "FAKETIME_NO_CACHE", "FAKETIME_DONT_FAKE_MONOTONIC"):
            server.env.pop(name)
        catalogue = {f"authorized_http:s{n}": {"authorization": "fixture", "stream": True, "cache": True,
                                               "url": f"http://127.0.0.1:{media_port}/{n}",
                                               "metadata": {"artist": "A", "title": f"T{n}"}} for n in range(SONGS)}
        (root / "sources.json").write_text(json.dumps(catalogue))
        server.env.update({"MUSIC_SOURCES_FILE": str(root / "sources.json"), "MUSIC_ALLOW_HTTP_SOURCES": "true",
                           "MUSIC_CACHE_MIN_FREE_BYTES": "0", **{k: str(v) for k, v in settings.items()}})
        try:
            server.start()
            clients = []
            for name in PEOPLE:
                login = httpx.post(f"{server.base}/api/login", json={"username": name, "password": world.PASSWORDS[name]})
                login.raise_for_status()
                clients.append(httpx.Client(base_url=server.base, headers={"X-Session-Id": login.json()["sessionId"]},
                                            timeout=60))
            pid, copies = server.process.pid, server.data / "cache" / "audio"
            time.sleep(1)
            rest = anon(pid)
            peak, watching = [rest], threading.Event()

            def watch():
                while not watching.wait(0.02):
                    peak.append(anon(pid))

            watcher = threading.Thread(target=watch)
            watcher.start()
            Media.requests = 0

            def listen(client):
                for n in range(SONGS):
                    assert len(client.get(f"/api/external/s{n}").content) == SONG
                # A seek in the last one.
                seek = client.get(f"/api/external/s{SONGS - 1}", headers={"Range": "bytes=4000000-4099999"})
                assert (seek.status_code, len(seek.content)) == (206, 100_000)

            with ThreadPoolExecutor(len(clients)) as pool:
                list(pool.map(listen, clients))
            asked, held = Media.requests, anon(pid)
            time.sleep(0.5)
            on_disk = sum(f.stat().st_size for f in copies.rglob("*") if f.is_file()) / MIB if copies.exists() else 0
            in_pages = pages(copies) if copies.exists() else 0.0
            for client in clients:
                client.post("/api/logout").raise_for_status()
            time.sleep(1)
            watching.set()
            watcher.join()
            return {"anon at rest": rest, "anon peak": max(peak), "anon after playing": held,
                    "anon after signing out": anon(pid), "copies on disk": on_disk, "pages of them": in_pages,
                    "requests to the source": asked}
        finally:
            server.stop()
            navidrome.shutdown()
            navidrome.server_close()


def main() -> None:
    binary = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "target/release/requiem-server").resolve()
    media = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Media)
    threading.Thread(target=media.serve_forever, daemon=True).start()
    report = {name: {k: round(v, 1) for k, v in measure(binary, settings, media.server_port).items()}
              for name, settings in SETTINGS.items()}
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()

"""Time one playlist import end to end in 0.X and in 1.0 (#85), against real YouTube Music.

    DOCKER_CONFIG=... ../../.venv/bin/python import_bench.py list [N]   # write the playlist once
    DOCKER_CONFIG=... ../../.venv/bin/python import_bench.py 0x|rust|both [path/to/requiem-server]

`list` reads N songs (default 12) from two YouTube Music albums and writes them as an owner's
export (CSV) under runtime/lab, so every run imports exactly the same positions. Each run then
starts a fresh Navidrome 0.64.2 container on 127.0.0.1 with its own data, sets up a managed
installation with one person, imports that file, and waits until the import stops. It prints the
wall time, the stage timings the import itself reports, the counts and the server's peak memory.

The import searches and downloads for real (yt-dlp, ytmusicapi), into a temporary library that
is removed at the end with the container. Nothing touches an installation in use.
"""
from __future__ import annotations

import csv
import io
import json
import os
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[2]
LAB = ROOT / "runtime/lab"
PLAYLIST = LAB / "import-bench.csv"
IMAGE = "deluan/navidrome@sha256:38dc2727bfcfd5ede290f8ada114fc90368146f265ae4701ddddbcbe2a44ee52"
LABEL = "io.github.davalonie.requiem.lab=true"
DOCKER = ["docker", "--config", os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config"))]
ALBUMS = ["Vetusta Morla Mapas", "Love of Lesbian 1999"]
PYTHON = ROOT / ".venv/bin/python"


def free_port() -> int:
    import socket
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait(predicate, seconds: float, step: float = 0.5) -> bool:
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            if predicate():
                return True
        except httpx.HTTPError:
            pass
        time.sleep(step)
    return False


def write_list(count: int) -> None:
    from ytmusicapi import YTMusic

    music = YTMusic()
    rows = []
    for query in ALBUMS:
        album = music.get_album(music.search(query, filter="albums", limit=1)[0]["browseId"])
        for track in album["tracks"]:
            if track.get("videoId") and track.get("duration_seconds") and len(rows) < count:
                rows.append([track["title"], ", ".join(a["name"] for a in track["artists"]), album["title"],
                             track["duration_seconds"] * 1000])
    LAB.mkdir(parents=True, exist_ok=True)
    out = io.StringIO()
    writer = csv.writer(out)
    writer.writerow(["Track Name", "Artist Name(s)", "Album Name", "Duration (ms)"])
    writer.writerows(rows)
    PLAYLIST.write_text(out.getvalue())
    print(f"{len(rows)} songs in {PLAYLIST}")


def peak_kb(pid: int) -> int | None:
    try:
        line = next(x for x in Path(f"/proc/{pid}/status").read_text().splitlines() if x.startswith("VmHWM:"))
        return int(line.split()[1])
    except (OSError, StopIteration):
        return None


def descendants(pid: int) -> list[int]:
    out = []
    for task in Path(f"/proc/{pid}/task").glob("*"):
        for child in (task / "children").read_text().split():
            out += [int(child), *descendants(int(child))]
    return out


def run(backend: str, binary: Path) -> dict:
    temp = Path(tempfile.mkdtemp(prefix=f"requiem-import-bench-{backend}-")).resolve()
    music, nd_data, data, keys, web = (temp / n for n in ("music", "nd-data", "data", "keys", "web"))
    for folder in (music, nd_data, data, keys, web):
        folder.mkdir(mode=0o700)
    technical = secrets.token_urlsafe(24)
    (keys / "managed").write_text("lab\n")
    (keys / "navidrome-admin.password").write_text(technical + "\n")
    container = f"requiem-lab-import-{secrets.token_hex(4)}"
    nd_port, app_port = free_port(), free_port()
    nd = f"http://127.0.0.1:{nd_port}"
    server = None
    try:
        subprocess.run([*DOCKER, "run", "-d", "--name", container, "--label", LABEL, "--log-driver", "none",
                        "--user", f"{os.getuid()}:{os.getgid()}", "-p", f"127.0.0.1:{nd_port}:4533",
                        "-v", f"{music}:{music}:ro", "-v", f"{nd_data}:/data",
                        "-e", f"ND_MUSICFOLDER={music}", "-e", "ND_DATAFOLDER=/data", "-e", "ND_LOGLEVEL=warn",
                        "-e", "ND_SCANNER_SCHEDULE=0", "-e", "ND_SCANNER_WATCHERWAIT=0",
                        "-e", "ND_LASTFM_ENABLED=false", "-e", "ND_LISTENBRAINZ_ENABLED=false",
                        "-e", "ND_ENABLEEXTERNALSERVICES=false", "-e", "ND_ENABLEINSIGHTSCOLLECTOR=false",
                        "--memory", "384m", IMAGE], check=True, stdout=subprocess.DEVNULL)
        if not wait(lambda: httpx.get(f"{nd}/ping", timeout=2).status_code == 200, 60):
            raise RuntimeError("Navidrome did not start")
        httpx.post(f"{nd}/auth/createAdmin", json={"username": "requiem-admin", "password": technical},
                   timeout=10).raise_for_status()
        env = {"PATH": os.environ["PATH"], "HOME": os.environ.get("HOME", str(temp)), "MUSIC_DIR": str(music),
               "NAVIDROME_URL": nd + ("/" if backend == "rust" else ""), "MUSIC_KEYS_DIR": str(keys),
               "MUSIC_COOKIE_SECURE": "false", "MUSIC_PUBLIC_ORIGIN": f"http://127.0.0.1:{app_port}",
               "MUSIC_YOUTUBE_CAPABILITIES": "stream,persist", "MUSIC_FREE_SPACE_RESERVE_BYTES": "0",
               "REQUIEM_DATA_DIR": str(data)}
        if backend == "rust":
            env.update({"REQUIEM_LISTEN": f"127.0.0.1:{app_port}", "REQUIEM_WEB_DIR": str(web),
                        "REQUIEM_HELPER_PYTHON": str(PYTHON),
                        "REQUIEM_HELPER_SCRIPT": str(ROOT / "server/helper/requiem_helper.py")})
            command, cwd = [str(binary)], ROOT
        else:
            env.update({"MUSIC_CACHE_DIR": str(temp / "cache"), "REQUIEM_LOW_DIR": str(temp / "low")})
            command = [str(PYTHON), "-m", "uvicorn", "main:app", "--host", "127.0.0.1", "--port", str(app_port),
                       "--no-access-log"]
            cwd = ROOT / "middleware"
        server = subprocess.Popen(command, cwd=cwd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        app = httpx.Client(base_url=f"http://127.0.0.1:{app_port}", timeout=120)
        if not wait(lambda: app.get("/health").status_code == 200, 60):
            raise RuntimeError(f"{backend} did not start: " + server.stderr.read1(4000).decode())
        setup = app.post("/api/setup/admin", json={"username": "ana", "password": "ana-lab-password"})
        setup.raise_for_status()
        session = {"x-session-id": setup.json()["sessionId"]}
        begin = time.monotonic()
        started = app.post("/api/import/file", headers=session,
                           json={"name": "Banco", "content": PLAYLIST.read_text()})
        started.raise_for_status()
        ident = started.json()["importId"]
        peaks: dict[int, int] = {}
        first_ready = first_playlist = None
        while True:
            view = app.get(f"/api/import/{ident}", headers=session).json()
            for pid in [server.pid, *descendants(server.pid)]:
                kb = peak_kb(pid)
                if kb:
                    peaks[pid] = max(peaks.get(pid, 0), kb)
            if first_ready is None and view.get("ready"):
                first_ready = round(time.monotonic() - begin, 1)
            if first_playlist is None and view.get("playlistId"):
                first_playlist = round(time.monotonic() - begin, 1)
            if view["status"] != "running":
                break
            if time.monotonic() - begin > 3600:
                raise RuntimeError("the import did not stop within an hour")
            time.sleep(0.5)
        wall = round(time.monotonic() - begin, 1)
        counts = {k: view.get(k) for k in ("total", "ready", "downloaded", "existing", "needsReview", "errors",
                                           "unavailable")}
        reasons = sorted({(i["state"], i.get("reason")) for i in view["items"] if i["state"] != "ready"})
        return {"backend": backend, "wall_s": wall, "first_song_ready_s": first_ready,
                "playlist_first_s": first_playlist, "status": view["status"],
                "phase": view["phase"], "counts": counts, "not_ready": reasons,
                "timings_s": {k: round(v, 1) for k, v in sorted(view.get("timings", {}).items())},
                "peak_kb": {"server": peaks.get(server.pid), "children": sum(v for p, v in peaks.items()
                                                                              if p != server.pid)}}
    finally:
        if server is not None:
            server.send_signal(signal.SIGTERM)
            try:
                server.wait(15)
            except subprocess.TimeoutExpired:
                server.kill()
        subprocess.run([*DOCKER, "rm", "-f", container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        shutil.rmtree(temp, ignore_errors=True)


def main(argv: list[str]) -> int:
    what = argv[0] if argv else "both"
    if what == "list":
        write_list(int(argv[1]) if len(argv) > 1 else 12)
        return 0
    if not PLAYLIST.exists():
        raise SystemExit("write the playlist first: import_bench.py list")
    binary = Path(argv[1] if len(argv) > 1 else ROOT / "target/debug/requiem-server").resolve()
    for backend in (["0x", "rust"] if what == "both" else [what]):
        print(json.dumps(run(backend, binary), ensure_ascii=False), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

"""The player of computers (#66) against the real server and a real Navidrome 0.66.0.

    tools/app/linux.sh bash -c 'cargo build --locked -p tauri-plugin-playback --example listen'
    python tools/lab/desktop_audio_lab.py path/to/requiem-server path/to/listen

`listen` runs inside the container of tools/app/linux.sh, without a sound device. Everything is temporary and
fictitious, as in library_lab.py, and listens on 127.0.0.1 only. It checks the three variants, a seek past what was
read, a session that is not valid, a server that goes away and comes back, and a certificate nobody vouches for.
Prints a JSON report and exits non-zero when a check fails.
"""
from __future__ import annotations

import json
import os
import secrets
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import httpx
from library_lab import IMAGE, LABEL, ROOT, Report, free_port, wait

SECONDS = 180


def song(folder: Path, temp: Path) -> None:
    """Noise in FLAC, too big to be read at once, with a large cover inside."""
    folder.mkdir(parents=True)
    cover = temp / "cover.jpg"
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=1500x1500", "-frames:v", "1",
                    "-q:v", "2", str(cover)], check=True)
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                    f"anoisesrc=d={SECONDS}:a=0.2:r=44100", "-i", str(cover), "-map", "0", "-map", "1", "-ac", "2",
                    "-c:a", "flac", "-c:v", "copy", "-disposition:v", "attached_pic", "-metadata", "title=Marejada",
                    "-metadata", "artist=Faro Sur", "-metadata", "album=Litoral", str(folder / "01.flac")], check=True)


class Player:
    def __init__(self, binary: Path):
        self.binary = binary

    def start(self, url: str, seconds: int, seek: int | None = None, session: str | None = None,
              rate: int | None = 50_000) -> subprocess.Popen:
        env = {**os.environ, "PODMAN_USERNS": os.environ.get("PODMAN_USERNS", "keep-id")}
        args = [str(self.binary), url, str(seconds), *([str(seek)] if seek is not None else [])]
        if session:
            env["REQUIEM_SESSION"] = session
        if rate:
            env["REQUIEM_RATE"] = str(rate)
        return subprocess.Popen(["docker", "run", "--rm", "--init", "--network", "host", "-e", "REQUIEM_SESSION",
                                 "-e", "REQUIEM_RATE",
                                 "-v", f"{self.binary}:{self.binary}:ro", "requiem-app-linux", *args],
                                env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)

    def hear(self, *args, **kwargs) -> list[dict]:
        out, _ = self.start(*args, **kwargs).communicate(timeout=60)
        return [json.loads(line) for line in out.splitlines()]


def first(lines, word, after=0):
    return next((x for x in lines if word in x["what"] and x["atMs"] >= after), None)


def reached(lines) -> int:
    return max((x["positionMs"] or 0 for x in lines), default=0)


def checks(report: Report, player: Player, base: str, session: str, track: str, restart) -> None:
    def variant(name, rate=50_000):
        url = f"{base}/api/stream/{track}" + (f"?variante={name}" if name != "original" else "")
        lines = player.hear(url, 9, 150_000, session=session, rate=rate)
        sought = first(lines, "seek")
        again = sought and first(lines, "Positioned", sought["atMs"])
        waits = len([x for x in lines if "waiting: true" in x["what"] and again and x["atMs"] > again["atMs"]])
        report.measures[name if rate else f"{name}, without telling the speed"] = {
            "waitsAfterSeek": waits,
            "firstSoundMs": (first(lines, "Positioned") or {}).get("atMs"),
                                 "bufferedAtSeekMs": sought and sought["bufferedMs"],
                                 "seekMs": again and again["atMs"] - sought["atMs"], "reachedMs": reached(lines)}
        if not rate:  # Only measured: the server sends 768 kbit/s then, and FLAC needs more.
            return
        report.check(f"{name}: plays, seeks and goes on", bool(again) and reached(lines) > 151_000 and not waits,
                     None if again else lines[-3:])

    # The saving copy is made the first time it is asked for: that wait is the server's.
    httpx.get(f"{base}/api/stream/{track}?variante=ahorro", headers={"X-Session-Id": session}, timeout=60)
    jobs = [threading.Thread(target=variant, args=a) for a in (("original",), ("ligera",), ("ahorro",), ("original", None))]
    [j.start() for j in jobs]
    [j.join() for j in jobs]

    lines = player.hear(f"{base}/api/stream/{track}", 9, session="not-a-session")
    report.check("a session that is not valid does not play", "Failed(Source)" in lines[-1]["what"], lines[-1])

    # Gone just before a seek past what was read, and back after four seconds.
    playing = player.start(f"{base}/api/stream/{track}", 22, 150_000, session=session)
    lines = []
    for line in playing.stdout:
        lines.append(json.loads(line))
        if len([x for x in lines if "Positioned" in x["what"]]) == 1 and "Positioned" in lines[-1]["what"]:
            restart(4)
    report.measures["outage"] = [(x["atMs"], x["what"], x["positionMs"]) for x in lines if x["what"] != "tick"]
    report.check("it goes on by itself when the server comes back", reached(lines) > 151_000, lines[-3:])


def untrusted(report: Report, player: Player, temp: Path) -> None:
    asked = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            asked.append(self.path)
            self.send_error(404)

        def log_message(self, *args):
            pass

    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=127.0.0.1",
                    "-addext", "subjectAltName=IP:127.0.0.1", "-keyout", str(temp / "key"), "-out", str(temp / "cert")],
                   check=True, capture_output=True)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(temp / "cert", temp / "key")
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    lines = player.hear(f"https://127.0.0.1:{server.server_port}/song", 9, session="secret-session")
    server.shutdown()
    report.check("a certificate nobody vouches for gets no request", not asked
                 and "Failed(Source)" in lines[-1]["what"], {"asked": asked, "last": lines[-1]})


def main(argv: list[str]) -> int:
    binary, listen = (Path(a).resolve() for a in argv)
    report, player = Report(), Player(listen)
    (ROOT / "runtime").mkdir(exist_ok=True)
    temp = Path(tempfile.mkdtemp(prefix="desktop-audio-lab-", dir=ROOT / "runtime"))
    music, nd_data, data, keys, web = (temp / n for n in ("music", "nd-data", "data", "keys", "web"))
    for folder in (music, nd_data, data, keys, web):
        folder.mkdir(mode=0o700)
    technical = secrets.token_urlsafe(24)
    (keys / "managed").write_text("lab\n")
    (keys / "navidrome-admin.password").write_text(technical + "\n")
    container = f"requiem-lab-desktop-{secrets.token_hex(4)}"
    nd_port, app_port = free_port(), free_port()
    nd, base = f"http://127.0.0.1:{nd_port}", f"http://127.0.0.1:{app_port}"
    podman = {**os.environ, "PODMAN_USERNS": os.environ.get("PODMAN_USERNS", "keep-id")}
    env = {"PATH": os.environ["PATH"], "REQUIEM_LISTEN": f"127.0.0.1:{app_port}", "REQUIEM_DATA_DIR": str(data),
           "REQUIEM_WEB_DIR": str(web), "MUSIC_DIR": str(music), "NAVIDROME_URL": nd + "/", "MUSIC_KEYS_DIR": str(keys),
           "MUSIC_COOKIE_SECURE": "false", "MUSIC_PUBLIC_ORIGIN": base, "MUSIC_FREE_SPACE_RESERVE_BYTES": "0"}
    server = None

    def up():
        nonlocal server
        with open(temp / "server.log", "a") as log:
            server = subprocess.Popen([str(binary)], env=env, stdout=log, stderr=log)
        if not wait(lambda: httpx.get(f"{base}/health", timeout=2).status_code == 200, 20, 0.1):
            raise RuntimeError("requiem-server did not start: " + (temp / "server.log").read_text()[-2000:])

    def restart(seconds):
        server.kill()
        server.wait()
        threading.Timer(seconds, up).start()

    try:
        subprocess.run(["docker", "run", "-d", "--name", container, "--label", LABEL, "--user",
                        f"{os.getuid()}:{os.getgid()}", "-p", f"127.0.0.1:{nd_port}:4533", "-v", f"{music}:{music}:ro",
                        "-v", f"{nd_data}:/data", "-e", f"ND_MUSICFOLDER={music}", "-e", "ND_DATAFOLDER=/data",
                        "-e", "ND_SCANNER_SCHEDULE=0", "-e", "ND_ENABLEEXTERNALSERVICES=false",
                        "-e", "ND_ENABLEINSIGHTSCOLLECTOR=false", f"docker.io/{IMAGE}"],
                       check=True, stdout=subprocess.DEVNULL, env=podman)
        if not wait(lambda: httpx.get(f"{nd}/ping", timeout=2).status_code == 200):
            raise RuntimeError("Navidrome did not start")
        httpx.post(f"{nd}/auth/createAdmin", json={"username": "requiem-admin", "password": technical},
                   timeout=10).raise_for_status()
        up()
        app = httpx.Client(base_url=base, timeout=60)
        made = app.post("/api/setup/admin", json={"username": "ana", "password": "ana-lab-password"})
        made.raise_for_status()
        session = made.json()["sessionId"]
        app.headers["X-Session-Id"] = session
        song(music / app.get("/api/me").json()["userId"] / "Faro Sur" / "Litoral", temp)
        app.post("/api/rescan").raise_for_status()
        songs: list[dict] = []

        def found():
            answer = app.get("/api/library/search3", params={"query": "", "songCount": 5}).json()
            songs[:] = answer["subsonic-response"].get("searchResult3", {}).get("song", [])
            return songs
        if not wait(found, 30):
            raise RuntimeError("the song was not indexed")
        report.measures["song"] = {k: songs[0].get(k) for k in ("suffix", "bitRate", "size", "duration")}
        checks(report, player, base, session, songs[0]["id"], restart)
        untrusted(report, player, temp)
    finally:
        if server is not None:
            server.terminate()
            server.wait(15)
        subprocess.run(["docker", "rm", "-f", container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        shutil.rmtree(temp, ignore_errors=True)
    print(json.dumps({"checks": report.checks, "measures": report.measures}, indent=1, ensure_ascii=False))
    return 1 if report.failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

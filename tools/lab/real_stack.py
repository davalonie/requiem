"""A real Navidrome and the built Requiem server, for the labs that need both. Temporary and fictitious.

Navidrome runs in a labelled container that listens on 127.0.0.1 only, with its own data; the music is generated tones.
NAVIDROME_BINARY is its program, for a computer without containers.
YouTube is the helper's fake (`server/helper/fake_ops.py`): `slow…` takes five seconds, `gone…` is not available.
"""
from __future__ import annotations

import http.client
import http.server
import json
import os
import secrets
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

import httpx
from library_lab import DOCKER, IMAGE, LABEL, ROOT, free_port, source_server, tone, wait

PASSWORD = "{}-lab-password"


class Stack:
    def __init__(self, songs: dict[str, tuple[str, ...]], image: str = IMAGE, web: Path | None = None, timezone: str = "UTC",
                 binary: Path = ROOT / "target/debug/requiem-server"):
        """`songs`: {key: (title, artist[, album])}, which an account gets with `save`."""
        self.image, self.binary, self.timezone = image, binary, timezone
        self.temp = Path(tempfile.mkdtemp(prefix="requiem-library-lab-")).resolve()
        for name in ("music", "nd-data", "data", "keys", "web", "staged"):
            (self.temp / name).mkdir(mode=0o700)
        self.music, self.web = self.temp / "music", web or self.temp / "web"
        self.technical = secrets.token_urlsafe(24)
        (self.temp / "keys/managed").write_text("lab\n")
        (self.temp / "keys/navidrome-admin.password").write_text(self.technical + "\n")
        for n, key in enumerate(songs):
            tone(self.temp / f"staged/{key}.mp3", 330 + 70 * n)
        self.source, port = source_server(self.temp / "staged", {})
        (self.temp / "sources.json").write_text(json.dumps({f"authorized_http:{key}": {
            "authorization": "lab tone", "stream": True, "persist": True, "url": f"http://127.0.0.1:{port}/{key}.mp3",
            "metadata": {"title": title, "artist": artist, "album": "".join(album)}} for key, (title, artist, *album) in songs.items()}))
        # The server gives its helper a clean environment, so what makes it a fake goes in its launcher.
        fake = {"REQUIEM_HELPER_EXTRA": "fake_ops", "REQUIEM_HELPER_FAKE_MUSIC": "1", "REQUIEM_HELPER_FAKE_DOWNLOAD": "1",
                "REQUIEM_HELPER_FAKE_RESOLVE": "1", "REQUIEM_HELPER_FAKE_DOWNLOAD_LOG": str(self.temp / "downloads.log")}
        (self.temp / "helper.py").write_text(f"import os, runpy\nos.environ.update({fake!r})\n"
                                             f"runpy.run_path({str(ROOT / 'server/helper/requiem_helper.py')!r}, run_name='__main__')\n")
        self.container = f"requiem-lab-library-{secrets.token_hex(4)}"
        self.nd_port, self.port = free_port(), free_port()
        self.nd, self.base = f"http://127.0.0.1:{self.nd_port}", f"http://127.0.0.1:{self.port}"
        self.server, self.navidrome, self.sessions, self.origin = None, None, {}, self.base

    def __enter__(self):
        try:
            self.start_navidrome()
            httpx.post(f"{self.nd}/auth/createAdmin", json={"username": "requiem-admin", "password": self.technical},
                       timeout=20).raise_for_status()
            self.start_server()
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        self.stop_server()
        self.stop_navidrome()
        self.source.shutdown()
        shutil.rmtree(self.temp, ignore_errors=True)

    def start_navidrome(self, image: str | None = None):
        music = self.music
        # As in compose.yaml: Navidrome's own first library is apart, and each person's is added to it.
        (music / "shared").mkdir(exist_ok=True)
        settings = {"ND_MUSICFOLDER": f"{music}/shared", "ND_LOGLEVEL": "warn", "TZ": self.timezone, "ND_SCANNER_SCHEDULE": "0",
                    "ND_SCANNER_WATCHERWAIT": "0", "ND_ENABLEEXTERNALSERVICES": "false", "ND_ENABLEINSIGHTSCOLLECTOR": "false"}
        if binary := os.environ.get("NAVIDROME_BINARY"):
            with open(self.temp / "navidrome.log", "ab") as log:
                self.navidrome = subprocess.Popen([binary], stdout=log, stderr=log, env={
                    "PATH": os.environ["PATH"], **settings, "ND_ADDRESS": "127.0.0.1", "ND_PORT": str(self.nd_port),
                    "ND_DATAFOLDER": str(self.temp / "nd-data")})
        else:
            subprocess.run([*DOCKER, "run", "-d", "--name", self.container, "--label", LABEL, "--log-driver", "json-file",
                            "--user", f"{os.getuid()}:{os.getgid()}", "-p", f"127.0.0.1:{self.nd_port}:4533",
                            "-v", f"{music}:{music}:ro", "-v", f"{self.temp / 'nd-data'}:/data", "-e", "ND_DATAFOLDER=/data",
                            *(x for name, value in settings.items() for x in ("-e", f"{name}={value}")),
                            "--memory", "384m", image or self.image], check=True, stdout=subprocess.DEVNULL)
        if not wait(lambda: httpx.get(f"{self.nd}/ping", timeout=2).status_code == 200, step=0.1):
            raise RuntimeError("Navidrome did not start: " + self.navidrome_log()[-2000:])

    def navidrome_log(self) -> str:
        if self.navidrome:
            return (self.temp / "navidrome.log").read_text()
        out = subprocess.run([*DOCKER, "logs", self.container], capture_output=True, text=True)
        return out.stdout + out.stderr

    def stop_navidrome(self):
        if self.navidrome:
            self.navidrome.terminate()
            self.navidrome.wait(15)
            self.navidrome = None
            return
        subprocess.run([*DOCKER, "stop", "-t", "10", self.container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        subprocess.run([*DOCKER, "rm", "-fv", self.container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def start_server(self):
        env = {"PATH": os.environ["PATH"], "REQUIEM_LISTEN": f"127.0.0.1:{self.port}", "REQUIEM_DATA_DIR": str(self.temp / "data"),
               "REQUIEM_WEB_DIR": str(self.web), "MUSIC_DIR": str(self.music), "NAVIDROME_URL": self.nd + "/",
               "MUSIC_KEYS_DIR": str(self.temp / "keys"), "MUSIC_COOKIE_SECURE": "false",
               "MUSIC_PUBLIC_ORIGIN": self.origin, "MUSIC_SOURCES_FILE": str(self.temp / "sources.json"),
               "MUSIC_ALLOW_HTTP_SOURCES": "true", "MUSIC_EXTERNAL_PROVIDERS": "off", "MUSIC_FREE_SPACE_RESERVE_BYTES": "0",
               "MUSIC_YOUTUBE_CAPABILITIES": "stream,persist", "REQUIEM_HELPER_PYTHON": sys.executable,
               "REQUIEM_HELPER_SCRIPT": str(self.temp / "helper.py")}
        self.log = open(self.temp / "server.log", "ab")
        self.server = subprocess.Popen([str(self.binary)], env=env, stdout=self.log, stderr=self.log)
        if not wait(lambda: httpx.get(f"{self.base}/health", timeout=2).status_code == 200, 20, 0.1):
            raise RuntimeError("requiem-server did not start: " + (self.temp / "server.log").read_text()[-3000:])

    def stop_server(self):
        if self.server:
            self.server.send_signal(signal.SIGTERM)
            try:
                self.server.wait(15)
            except subprocess.TimeoutExpired:
                self.server.kill()
            self.server = None

    def people(self, *names: str):
        """Accounts through Requiem; the first one administers."""
        first, *rest = names
        made = httpx.post(f"{self.base}/api/setup/admin", headers={"origin": self.origin}, json={"username": first, "password": PASSWORD.format(first)}, timeout=60)
        self.sessions[first] = made.raise_for_status().json()["sessionId"]
        for name in rest:
            self.call(first, "POST", "/api/admin/accounts", json={"username": name, "password": PASSWORD.format(name)}).raise_for_status()
            self.login(name)

    def login(self, name: str):
        made = httpx.post(f"{self.base}/api/login", headers={"origin": self.origin}, json={"username": name, "password": PASSWORD.format(name)}, timeout=60)
        self.sessions[name] = made.raise_for_status().json()["sessionId"]

    def call(self, who: str, method: str, path: str, **kwargs) -> httpx.Response:
        return httpx.request(method, self.base + path, headers={"x-session-id": self.sessions[who]}, timeout=120, **kwargs)

    def sub(self, who: str, verb: str, **params) -> dict:
        return self.call(who, "GET", f"/api/library/{verb}", params=params).json()["subsonic-response"]

    def save(self, who: str, *keys: str) -> dict[str, str]:
        """{key: song id}, once Navidrome has them."""
        for key in keys:
            answer = self.call(who, "POST", f"/api/sources/{key}/save").json()
            assert answer == {"saved": True, "indexed": True}, answer
        catalogue = json.loads((self.temp / "sources.json").read_text())
        songs = {s["title"]: s["id"] for s in self.songs(who)}
        return {key: songs[catalogue[f"authorized_http:{key}"]["metadata"]["title"]] for key in keys}

    def songs(self, who: str) -> list[dict]:
        return self.sub(who, "search3", query="", songCount=500).get("searchResult3", {}).get("song", [])

    def playlists(self, who: str) -> dict[str, list[str]]:
        """{name or «name (n)»: titles in order}."""
        out: dict[str, list[str]] = {}
        for p in self.sub(who, "getPlaylists").get("playlists", {}).get("playlist", []):
            name = p["name"] if p["name"] not in out else f"{p['name']} ({sum(k.startswith(p['name']) for k in out) + 1})"
            out[name] = [s["title"] for s in self.sub(who, "getPlaylist", id=p["id"])["playlist"].get("entry", [])]
        return out


class Vite:
    """The page from its sources, so a lab can reach its modules (`import('/src/lib/…')`)."""

    def __init__(self):
        self.port = free_port()
        self.config = ROOT / f"frontend/vite.lab-{self.port}.config.mjs"
        self.cache = Path(tempfile.mkdtemp(prefix="requiem-vite-"))
        self.config.write_text("import base from './vite.config.js';\nexport default env => ({...base(env), "
                               f"cacheDir: {json.dumps(str(self.cache))}, server: {{port: {self.port}, strictPort: true, hmr: false, ws: false}}}});\n")
        self.process = subprocess.Popen(["node", "node_modules/vite/bin/vite.js", "--config", self.config.name], cwd=ROOT / "frontend",
                                        env={**os.environ, "REQUIEM_CORE_PREBUILT": "1"}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def __enter__(self):
        if not wait(lambda: httpx.get(f"http://localhost:{self.port}/").status_code == 200, 30, 0.1):
            raise RuntimeError("vite did not start")
        return self

    def __exit__(self, *_):
        self.process.terminate()
        self.process.wait(10)
        self.config.unlink(missing_ok=True)
        shutil.rmtree(self.cache, ignore_errors=True)


class Proxy:
    """What stands between the page and the server, to cut it, lose its answers or make them wait.

    `down`: nobody answers. `lose`: [text, times]: requests whose «METHOD /path» contains the text reach the server, but
    their answer does not come back. `refuse`: {text: status}. `seen`: every request that arrived. `page`: the port of
    whoever gives the page, when it is not the server."""

    def __init__(self, port: int, page: int | None = None):
        self.target, self.page, self.down, self.lose, self.refuse, self.seen = port, page, False, {}, {}, []
        proxy = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def cut(self):
                self.close_connection = True
                self.connection.shutdown(2)

            def pass_on(self):
                if proxy.down:
                    return self.cut()
                body = self.rfile.read(int(self.headers.get("content-length") or 0))
                what = f"{self.command} {self.path}"
                proxy.seen.append((what, body.decode("utf-8", "replace")))
                for text, status in proxy.refuse.items():
                    if text in what:
                        self.send_response(status)
                        self.send_header("content-length", "0")
                        return self.end_headers()
                port = proxy.target if self.path.startswith("/api") or not proxy.page else proxy.page
                server = http.client.HTTPConnection("localhost" if port == proxy.page else "127.0.0.1", port, timeout=120)
                headers = {k: v for k, v in self.headers.items() if k.lower() not in {"connection", "accept-encoding"}}
                server.request(self.command, self.path, body, headers)
                answer = server.getresponse()
                data = answer.read()
                for text, times in list(proxy.lose.items()):
                    if text in what and times > 0:
                        proxy.lose[text] = times - 1
                        return self.cut()
                self.send_response(answer.status)
                for name, value in answer.getheaders():
                    if name.lower() not in {"connection", "transfer-encoding", "content-length"}:
                        self.send_header(name, value)
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
                server.close()

            do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = pass_on

        class Quiet(http.server.ThreadingHTTPServer):
            def handle_error(self, *args):   # A page that closes half way is part of the test.
                pass

        self.server = Quiet(("127.0.0.1", 0), Handler)
        self.base = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

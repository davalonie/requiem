"""Replay a reference scenario against the Rust server and write a capture comparable to 0.X (#78, #92).

    python -m harness.rust scenarios/preferences.json /tmp/out.json [--binary PATH]

The server is the release candidate itself: the ``requiem-server`` binary as a loopback child
process, with a temporary data folder and the same fake Navidrome as the 0.X captures, served
over loopback HTTP. Nothing reaches a real installation (``guard.check_http_target``).

The world is the 1.0 equivalent of ``world.py``: until the 0.X converter (#90) exists, the
harness writes the 1.0 rows directly, after a first start has created the schema. It runs with
an external Navidrome (no managed marker), because the 0.X world shares one library between
several people, which a managed 1.0 installation refuses by design (#77).

Steps on routes the server does not serve yet are not sent: the capture records them as
``pending`` with their owning issue, and the comparator reports them without failing. Their
effects are absent, so the final state is only compared once a scenario has no pending step.
"""
from __future__ import annotations

import hashlib
import http.server
import json
import os
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path
from urllib.parse import parse_qsl, urlencode

import httpx

from . import guard, state, world
from .capture import KEPT_HEADERS, _body, _expand, _lookup, _raw_body, settings
from .fake_navidrome import HOST

ROOT = Path(__file__).resolve().parents[3]
ROUTES = json.loads((Path(__file__).resolve().parents[1] / "routes.json").read_text())["operations"]

# Routes the Rust server serves, by owning issue. A scenario step on any other route is pending.
PORTED = {
    "GET /health", "GET /api/version", "GET /api/stats",
    "POST /api/login", "GET /api/me", "POST /api/logout",
    "GET /api/library/{subpath:path}", "GET /api/track-preferences", "PUT /api/track-preferences",
    "GET /api/sources", "GET /api/sources/{source}/{source_id}/capabilities", "POST /api/sources/{source_id}/save",
    "POST /api/rescan", "DELETE /api/track/{track_id}",
    "POST /api/listening/events", "GET /api/listening/summary",
    "GET /api/mixed-playlists", "POST /api/mixed-playlists", "GET /api/mixed-playlists/{key}",
    "PUT /api/mixed-playlists/{key}", "DELETE /api/mixed-playlists/{key}",
    "POST /api/mixed-playlists/{key}/export-navidrome", "POST /api/recent-playlists", "GET /api/recent-playlists",
    "POST /api/playlists/{playlist_id}/edit", "PUT /api/playlist-covers/{kind}/{playlist_id}",
    "GET /api/playlists/membership", "PUT /api/playlists/{playlist_id}/membership",
    "POST /api/search", "POST /api/search/artists", "GET /api/artist/{channel_id}",
    "GET /api/artist/{channel_id}/songs", "GET /api/album/{browse_id}",
    "GET /api/stream/{track_id}", "POST /api/stream/preparar",
    "GET /api/preview/{video_id}", "POST /api/preview/{video_id}/prepare", "GET /api/external/{source_id}",
    "POST /api/download", "GET /api/status/{job_id}", "POST /api/jobs/{job_id}/cancel", "GET /api/downloads",
    "DELETE /api/downloads/{job_id}", "POST /api/downloads/{job_id}/retry",
    "POST /api/import/spotify", "POST /api/import/file", "GET /api/imports", "GET /api/import/{import_id}",
    "DELETE /api/import/{import_id}", "POST /api/import/{import_id}/decision",
    "POST /api/import/{import_id}/cancel", "POST /api/import/{import_id}/attach",
    "GET /api/manual-inbox", "DELETE /api/manual-inbox/{ident}", "POST /api/manual-inbox/{ident}/refresh",
    "POST /api/manual-inbox/{ident}/upload",
    "GET /api/home/playlists",
    "POST /api/home/playlists/refresh",
    "POST /api/home/weekly",
    "GET /api/home/artists",
    "GET /api/home/playlists/{key}",
    "POST /api/home/playlists/{key}/save",
    "GET /api/home/settings",
    "PUT /api/home/settings",
    "POST /api/home/continue",
    "GET /api/home/releases", "GET /api/home/releases/{key}", "GET /api/home/releases/{key}/cover",
    "GET /api/import-batch", "POST /api/import-batch/zip", "POST /api/import-batch/spotify",
    "GET /api/import-batch/config", "PUT /api/import-batch/config", "GET /api/import-batch/{ident}",
    "DELETE /api/import-batch/{ident}", "POST /api/import-batch/{ident}/start",
    "POST /api/import-batch/{ident}/resume", "POST /api/import-batch/{ident}/remove",
    "POST /api/import-batch/{ident}/pause",
}

# 1.0 names jobs with UUIDs, as a real 0.X installation did (uuid4). The reference world's readable
# job ids cannot exist in 1.0, so they are seeded under these UUIDs: requests name the UUID and
# answers and state name the world id again before the comparison (see README).
ALIASES = {
    "dl-half": "00000000-0000-4000-8000-00000000d1a1",
    "dl-done": "00000000-0000-4000-8000-00000000d1a2",
}


def _alias(text: str) -> str:
    for world_id, uuid_text in ALIASES.items():
        text = text.replace(world_id, uuid_text)
    return text


def _unalias(value):
    text = json.dumps(value, ensure_ascii=False)
    for world_id, uuid_text in ALIASES.items():
        text = text.replace(uuid_text, world_id)
    return json.loads(text)


def route_of(method: str, path: str) -> dict | None:
    """The inventory entry a request falls under, matching FastAPI's path templates."""
    bare = path.split("?", 1)[0]
    for op in ROUTES:
        if op["method"] != method:
            continue
        pattern = re.sub(r"\{[^}:]+:path\}", ".+", op["path"])
        pattern = re.sub(r"\{[^}]+\}", "[^/]+", pattern)
        if re.fullmatch(pattern, bare):
            return op
    return None


# ── Fake Navidrome over loopback ─────────────────────────────────────────────────────────────────


class _Navidrome(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, fake):
        self.fake, self.lock = fake, threading.Lock()
        super().__init__(("127.0.0.1", 0), _Handler)


class _Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def _serve(self):
        length = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(length) if length else b""
        path, _, query = self.path.partition("?")
        pairs = parse_qsl(query, keep_blank_values=True)
        # The fake reads Subsonic parameters from the query; Requiem 1.0 sends them as a POST form.
        if path.startswith("/rest/") and self.headers.get("content-type", "").startswith("application/x-www-form"):
            pairs += parse_qsl(body.decode(), keep_blank_values=True)
            body = b""
        url = f"http://{HOST}{path}" + (f"?{urlencode(pairs)}" if pairs else "")
        headers = {k: v for k, v in self.headers.items() if k.lower() not in {"host", "content-length"}}
        request = httpx.Request("GET" if path.startswith("/rest/") else self.command, url, headers=headers,
                                content=body)
        try:
            with self.server.lock:
                response = self.server.fake(request)
                data = response.read()
        except httpx.ConnectError:
            self.close_connection = True  # Navidrome down: the connection drops without an answer.
            return
        self.send_response(response.status_code)
        for name, value in response.headers.items():
            if name.lower() not in {"content-length", "transfer-encoding", "connection"}:
                self.send_header(name, value)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PUT = do_DELETE = _serve


# ── The 1.0 world ────────────────────────────────────────────────────────────────────────────────


def seed(data_dir: Path) -> None:
    """The rows of ``world.py`` that ported routes read, in the 1.0 schema."""
    ms = world.EPOCH * 1000
    with sqlite3.connect(data_dir / "requiem.db") as c:
        c.execute("PRAGMA foreign_keys=ON")
        for n, (username, ident, role, account_state, library) in enumerate(world.ACCOUNTS, start=1):
            c.execute("INSERT INTO accounts VALUES(?,?,?,?,?,?,?)",
                      (n, ident, username, role, account_state, ms - 90 * world.DAY * 1000, ms))
            c.execute("INSERT OR IGNORE INTO libraries VALUES(?,?,?,0)", (library, library, f"Library {library}"))
            c.execute("INSERT INTO account_libraries VALUES(?,?,'read')", (n, library))
        # ana's favourite external track, kept as she reported it.
        c.execute("INSERT INTO tracks(id,source,source_id,title,artist_credit,album,duration_ms,first_seen_at_ms) "
                  "VALUES(1,'youtube','yt-ref-0001','Remoto','Ola Lenta','',210000,?)", (ms - 3 * world.DAY * 1000,))
        digest = hashlib.sha256(b"reference:yt-ref-0001").digest()[:16]
        c.execute("INSERT INTO track_reports(id,digest,source,source_id,title,artist_credit,album,duration_ms) "
                  "VALUES(1,?,'youtube','yt-ref-0001','Remoto','Ola Lenta','',210000)", (digest,))
        c.execute("INSERT INTO track_preferences VALUES(1,1,1,1,4,?)", (ms - 3 * world.DAY * 1000,))
        # ana's forty plays: the same ids and instants as 0.X, whose start consumes six ids first.
        ids = world.SeededIds(world.SEED)
        for _ in range(6):
            ids.uuid4()
        for owner, ident, event, received in world.history(ids):
            track = event["track"]
            track_id, report_id = _report(c, track, ms)
            c.execute("INSERT INTO listens(account_id,event_id,track_id,report_id,played_at_ms,received_at_ms,"
                      "listened_ms,content_hash) VALUES((SELECT id FROM accounts WHERE navidrome_user_id=?),?,?,?,?,?,?,?)",
                      (owner, uuid.UUID(ident).bytes, track_id, report_id, event["started_at"] * 1000,
                       received * 1000, round(event["listened_seconds"] * 1000), content_hash(event)))
        # ana's mixed playlist: the same recording at two positions, entry ids from the same sequence as 0.X.
        playlist = c.execute("INSERT INTO playlists(public_id,account_id,name,revision,updated_at_ms) VALUES(?,"
                             "(SELECT id FROM accounts WHERE navidrome_user_id='u-ana'),'Mezcla de ana',3,?) RETURNING id",
                             (uuid.UUID("6b1f0d5e-0000-4000-8000-00000000a001").bytes, ms - 2 * world.DAY * 1000)).fetchone()[0]
        for position, t in enumerate((world.track("navidrome", "s-a1", "Brisa", "Faro Sur", 200, "Costa"),
                                      world.track("youtube", "yt-ref-0001", "Remoto", "Ola Lenta", 210),
                                      world.track("navidrome", "s-a1", "Brisa", "Faro Sur", 200, "Costa"))):
            track_id, report_id = _report(c, t, ms)
            c.execute("INSERT INTO playlist_entries VALUES(?,?,?,?,?)",
                      (playlist, position, ids.uuid4().bytes, track_id, report_id))
        # carla's OIDC link, with her Subsonic credential sealed by the server's own key.
        from cryptography.fernet import Fernet
        salt = hashlib.sha256(b"reference:carla").hexdigest()[:12]
        credential = {"username": "carla", "salt": salt,
                      "token": hashlib.md5((world.PASSWORDS["carla"] + salt).encode()).hexdigest()}
        sealed = Fernet((data_dir / "credential.key").read_text().strip()).encrypt_at_time(
            json.dumps(credential).encode(), world.EPOCH)  # The server's clock reads the reference epoch.
        c.execute("INSERT INTO oidc_links VALUES('https://id.reference.invalid/application/o/requiem/','sub-carla',"
                  "3,?,1)", (sealed,))
        # ana's downloads: one running when the previous process stopped (the server's start turns
        # it into an error), one done. File paths are relative to her library in 1.0.
        for job, world_id, state_, created, finished, video, title, path, size in (
                (901, "dl-half", "running", world.EPOCH - 600, None, "yt-ref-0002", "A medias", None, None),
                (902, "dl-done", "done", world.EPOCH - 5 * world.DAY, world.EPOCH - 5 * world.DAY + 40,
                 "yt-ref-0003", "Completa", "Ola Lenta/Completa.m4a", 41000)):
            report = _report(c, world.track("youtube", video, title, "Ola Lenta", None), ms)[1]
            c.execute("INSERT INTO jobs(id,public_id,account_id,kind,state,created_at_ms,updated_at_ms,finished_at_ms) "
                      "VALUES(?,?,(SELECT id FROM accounts WHERE navidrome_user_id='u-ana'),'download',?,?,?,?)",
                      (job, uuid.UUID(ALIASES[world_id]).bytes, state_, created * 1000, created * 1000,
                       None if finished is None else finished * 1000))
            c.execute("INSERT INTO downloads(account_id,job_id,library_id,video_id,report_id,origin,stage,file_path,"
                      "file_size_bytes,completed_at_ms) VALUES((SELECT id FROM accounts WHERE navidrome_user_id='u-ana'),"
                      "?,(SELECT library_id FROM account_libraries a JOIN accounts u ON u.id=a.account_id "
                      "WHERE u.navidrome_user_id='u-ana'),?,?,'youtube',?,?,?,?)",
                      (job, video, report, "downloading" if state_ == "running" else None, path, size,
                       None if finished is None else finished * 1000))


def content_hash(event: dict) -> bytes:
    """The JSON 0.X compared for a retried play (pydantic's model_dump_json), as server/src/listening.rs."""
    t = event["track"]
    track = {"source": t["source"], "source_id": t["source_id"], "title": t["title"], "artist": t["artist"],
             "album": t.get("album", ""), "duration": None if t.get("duration") is None else float(t["duration"]),
             "recording_mbid": t.get("recording_mbid"), "artist_mbids": t.get("artist_mbids", []),
             "isrc": t.get("isrc")}
    text = json.dumps({"id": event["id"], "track": track, "started_at": event["started_at"],
                       "listened_seconds": float(event["listened_seconds"])}, separators=(",", ":"), ensure_ascii=False)
    return hashlib.sha256(text.encode()).digest()[:16]


def _report(c: sqlite3.Connection, track: dict, ms: int) -> tuple[int, int]:
    """A track and its report as the server interns them; the digest only needs to be unique here."""
    duration = None if track.get("duration") is None else round(track["duration"] * 1000)
    c.execute("INSERT OR IGNORE INTO tracks(source,source_id,title,artist_credit,album,duration_ms,first_seen_at_ms) "
              "VALUES(?,?,?,?,?,?,?)", (track["source"], track["source_id"], track["title"], track["artist"],
                                        track.get("album", ""), duration, ms))
    track_id = c.execute("SELECT id FROM tracks WHERE source=? AND source_id=?",
                         (track["source"], track["source_id"])).fetchone()[0]
    digest = hashlib.sha256(json.dumps(track, sort_keys=True).encode()).digest()[:16]
    c.execute("INSERT OR IGNORE INTO track_reports(digest,source,source_id,title,artist_credit,album,duration_ms) "
              "VALUES(?,?,?,?,?,?,?)", (digest, track["source"], track["source_id"], track["title"], track["artist"],
                                        track.get("album", ""), duration))
    return track_id, c.execute("SELECT id FROM track_reports WHERE digest=?", (digest,)).fetchone()[0]


def faketime() -> Path | None:
    """libfaketime, so the server's clock starts at the reference epoch like 0.X's frozen one."""
    named = os.environ.get("REQUIEM_FAKETIME_LIB")
    candidates = [Path(named)] if named else [Path("/usr/lib/x86_64-linux-gnu/faketime/libfaketime.so.1"),
                                              Path("/usr/lib/faketime/libfaketime.so.1")]
    return next((p for p in candidates if p.is_file()), None)


# ── The server ───────────────────────────────────────────────────────────────────────────────────


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self, binary: Path, temp_root: Path, navidrome_url: str):
        self.binary, self.port = binary, _free_port()
        self.base = f"http://127.0.0.1:{self.port}"
        self.data = temp_root / "data"
        web, music = temp_root / "web", temp_root / "music"
        for folder in (self.data, web, music):
            folder.mkdir(exist_ok=True)
        guard.check_http_target(self.base, True, self.data, temp_root)
        self.env = {"PATH": os.environ.get("PATH", ""), "REQUIEM_LISTEN": f"127.0.0.1:{self.port}",
                    "REQUIEM_DATA_DIR": str(self.data), "REQUIEM_WEB_DIR": str(web), "MUSIC_DIR": str(music),
                    "NAVIDROME_URL": navidrome_url, "MUSIC_PUBLIC_ORIGIN": "http://testserver",
                    # The recommendation providers stay at home: no request leaves a reference run.
                    "MUSIC_EXTERNAL_PROVIDERS": "off"}
        clock = faketime()
        if clock is None:
            raise RuntimeError("libfaketime is needed (apt install faketime, or set REQUIEM_FAKETIME_LIB)")
        # The server's wall clock stands still at the reference epoch plus the scenario's ticks, as 0.X's
        # frozen clock did. Monotonic time stays real for timers and timeouts.
        self.clock_file, self.now = temp_root / "faketime", world.EPOCH
        self.advance(0)
        self.env.update({"LD_PRELOAD": str(clock), "FAKETIME_TIMESTAMP_FILE": str(self.clock_file),
                         "FAKETIME_NO_CACHE": "1", "FAKETIME_DONT_FAKE_MONOTONIC": "1", "TZ": "UTC"})
        self.process: subprocess.Popen | None = None

    def advance(self, seconds: float) -> None:
        self.now += seconds
        # An absolute time without "@" is a stopped clock for libfaketime.
        stamp = time.strftime("%Y-%m-%d %H:%M:%S", time.gmtime(self.now))
        self.clock_file.write_text(stamp + "\n")

    def start(self) -> None:
        self.process = subprocess.Popen([str(self.binary)], env=self.env, stdout=subprocess.DEVNULL,
                                        stderr=subprocess.PIPE)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                raise RuntimeError(f"requiem-server exited: {self.process.stderr.read().decode()[-2000:]}")
            try:
                if httpx.get(f"{self.base}/health", timeout=1).status_code == 200:
                    return
            except httpx.TransportError:
                time.sleep(0.05)
        raise RuntimeError("requiem-server did not answer /health")

    def stop(self) -> None:
        if self.process and self.process.poll() is None:
            self.process.send_signal(signal.SIGTERM)
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()


def build() -> Path:
    subprocess.run(["cargo", "build", "--locked", "-q", "-p", "requiem-server"], cwd=ROOT, check=True)
    return ROOT / "target" / "debug" / "requiem-server"


def run(scenario_path: Path, binary: Path | None = None) -> dict:
    scenario = json.loads(scenario_path.read_text())
    binary = binary or build()
    temp_root = Path(tempfile.mkdtemp(prefix=guard.TEMP_PREFIX))
    fake = world.navidrome()
    navidrome = _Navidrome(fake)
    threading.Thread(target=navidrome.serve_forever, daemon=True).start()
    server = Server(binary, temp_root, f"http://127.0.0.1:{navidrome.server_port}/")
    server.env.update(settings(scenario, temp_root))
    try:
        server.start()  # Creates and migrates the databases.
        server.stop()
        seed(server.data)
        server.start()
        return _replay(scenario, server, fake)
    finally:
        server.stop()
        navidrome.shutdown()
        navidrome.server_close()
        shutil.rmtree(temp_root, ignore_errors=True)


# Work still moving: an import running, a batch playlist whose import has not been noted as
# stopped, or a running batch with a playlist waiting for the next start.
MOVING = """SELECT (SELECT count(*) FROM jobs WHERE kind='playlist_import' AND state='running')
  + (SELECT count(*) FROM import_batch_playlists p JOIN jobs b ON b.id=p.job_id
     JOIN jobs i ON i.public_id=p.import_public
     WHERE p.state='running' AND b.state='running' AND i.state<>'running')
  + (SELECT count(*) FROM jobs b WHERE b.kind='import_batch' AND b.state='running'
     AND EXISTS (SELECT 1 FROM import_batch_playlists p WHERE p.job_id=b.id AND p.state='waiting')) AS n"""


def settle(data_dir: Path, limit: float = 120) -> None:
    """Wait until no import is running and no batch is about to start one. 0.X's test client ran an
    import before answering (and the capture waits for a batch's chained imports); 1.0 runs them
    after, so their effects are recorded with the step that started them."""
    deadline = time.monotonic() + limit
    while time.monotonic() < deadline:
        running = state._rows(data_dir / "requiem.db", MOVING)
        if not running or running[0]["n"] == 0:
            time.sleep(0.1)  # The worker leaves its reservation right after its last save.
            return
        time.sleep(0.05)
    raise RuntimeError("an import did not finish")


def _replay(scenario: dict, server: Server, fake) -> dict:
    variables: dict[str, str] = {}
    steps = []
    previous = _unalias(state.logical_v1(server.data, fake))
    calls_seen = 0
    with httpx.Client(base_url=server.base, headers={"host": "testserver"}, timeout=60) as client:
        for step in scenario["steps"]:
            if "tick" in step:
                server.advance(step["tick"])
                steps.append({"id": step["id"], "tick": step["tick"]})
                continue
            if "navidrome" in step:
                fake.available = step["navidrome"] == "up"
                steps.append({"id": step["id"], "navidrome": step["navidrome"]})
                continue
            op = route_of(step["method"], step["path"])
            route = f"{op['method']} {op['path']}" if op else None
            if route not in PORTED:
                steps.append({"id": step["id"], "pending": op["issue"] if op else "unknown route"})
                continue
            headers = dict(_expand(step.get("headers", {}), variables))
            session = variables.get(step["as"]) if step.get("as") else None
            if step.get("client") == "web":
                headers.setdefault("x-music-client", "web")
                if session:
                    headers["cookie"] = f"music_session={session}"
            elif session:
                headers["x-session-id"] = session
            client.cookies.clear()
            response = client.request(step["method"], _alias(_expand(step["path"], variables)), headers=headers,
                                      json=_expand(step["json"], variables) if "json" in step else None,
                                      content=_raw_body(step))
            settle(server.data)
            record = {
                "id": step["id"],
                "request": {"method": step["method"], "path": step["path"], "client": step.get("client", "app"),
                            "as": step.get("as")},
                "status": response.status_code,
                "headers": {k: response.headers.get(k) for k in KEPT_HEADERS if k in response.headers},
                "body": _unalias(_body(response)),
            }
            for name, source in step.get("save", {}).items():
                if source == "cookie":
                    variables[name] = response.cookies.get("music_session")
                else:
                    variables[name] = _lookup(record["body"]["json"], source)
            current = _unalias(state.logical_v1(server.data, fake))
            record["effects"] = {"navidrome": fake.calls[calls_seen:], "external": []}
            record["state_changes"] = state.diff(previous, current)
            calls_seen, previous = len(fake.calls), current
            steps.append(record)
    for name in state.PENDING_V1:
        previous.pop(name, None)
    return {"format": 1, "scenario": scenario["name"], "backend": "rust-1.0", "epoch": world.EPOCH,
            "seed": world.SEED, "steps": steps, "final_state": previous, "final_state_pending": state.PENDING_V1}


def main(argv: list[str]) -> int:
    binary = Path(argv[argv.index("--binary") + 1]) if "--binary" in argv else None
    paths = [a for i, a in enumerate(argv) if a != "--binary" and (i == 0 or argv[i - 1] != "--binary")]
    capture = run(Path(paths[0]).resolve(), binary)
    out = Path(paths[1]).resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(capture, indent=1, sort_keys=True, ensure_ascii=False) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

"""Library routes (#78) against a real Navidrome 0.66.0, with the Rust server in managed mode.

    cargo build --locked -p requiem-server
    DOCKER_CONFIG=... ../../.venv/bin/python library_lab.py [path/to/requiem-server]

Everything is temporary and fictitious: a fresh Navidrome container listening on 127.0.0.1 only,
labelled as a lab container, with its own data; generated tones as music; a loopback HTTP server
as the administrator-authorised source. The server runs under ``strace -e trace=connect``, so
the run also proves that it connects to nothing but the configured Navidrome and source.
Prints a JSON report and exits non-zero when a check fails. Removes the container and files.
"""
from __future__ import annotations

import http.server
import json
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import httpx

ROOT = Path(__file__).resolve().parents[2]
# deluan/navidrome:0.66.0, pinned by digest so the run never pulls another build.
IMAGE = "deluan/navidrome@sha256:3df0fca81d2b81d3ccff31ab654dff091f87925aaf88ff1724fc4a6baed2e04f"
LABEL = "io.github.davalonie.requiem.lab=true"
DOCKER = ["docker", "--config", os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config"))]
SOURCES = {"cc-shared": ("Compartida", "Faro Sur"), "cc-own": ("Propia", "Faro Sur"), "cc-other": ("Ajena", "Bruma Clara")}


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Report:
    def __init__(self):
        self.checks: list[dict] = []
        self.measures: dict = {}

    def check(self, name: str, ok: bool, detail=None) -> bool:
        self.checks.append({"check": name, "ok": bool(ok), **({"detail": detail} if detail is not None else {})})
        return bool(ok)

    @property
    def failed(self):
        return [c for c in self.checks if not c["ok"]]


def tone(path: Path, frequency: int) -> None:
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i",
                    f"sine=frequency={frequency}:duration=40", "-c:a", "libmp3lame", str(path)], check=True)


def source_server(folder: Path, hits: dict) -> tuple[http.server.ThreadingHTTPServer, int]:
    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            name = self.path.strip("/")
            hits[name] = hits.get(name, 0) + 1
            data = (folder / name).read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", "audio/mpeg")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, server.server_port


def wait(predicate, seconds=60, step=0.5):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            if predicate():
                return True
        except (httpx.HTTPError, OSError):
            pass
        time.sleep(step)
    return False


def memory(pid: int) -> dict:
    """Resident memory of the server after the run, from smaps_rollup (kB)."""
    fields = {}
    for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()[1:]:
        name, value = line.split(":", 1)
        if name in {"Rss", "Pss", "Pss_Anon", "Pss_File", "Anonymous"}:
            fields[name] = int(value.split()[0])
    return fields


def connections(trace: Path) -> list[str]:
    """Every connect() destination the server attempted, as family:address."""
    found = set()
    for line in trace.read_text().splitlines():
        if "connect(" not in line:
            continue
        if m := re.search(r'sin_port=htons\((\d+)\), sin_addr=inet_addr\("([^"]+)"\)', line):
            found.add(f"inet:{m.group(2)}:{m.group(1)}")
        elif m := re.search(r'sin6_port=htons\((\d+)\).*inet_pton\(AF_INET6, "([^"]+)"', line):
            found.add(f"inet6:[{m.group(2)}]:{m.group(1)}")
        elif m := re.search(r'sun_path="([^"]*)"', line):
            found.add(f"unix:{m.group(1)}")
        else:
            found.add("other:" + line.split("connect(", 1)[1][:80])
    return sorted(found)


def run(binary: Path) -> Report:
    report = Report()
    temp = Path(tempfile.mkdtemp(prefix="requiem-library-lab-")).resolve()
    music, nd_data, data, keys, web, staged = (temp / n for n in ("music", "nd-data", "data", "keys", "web", "staged"))
    for folder in (music, nd_data, data, keys, web, staged):
        folder.mkdir(mode=0o700)
    technical = secrets.token_urlsafe(24)
    (keys / "managed").write_text("lab\n")
    (keys / "navidrome-admin.password").write_text(technical + "\n")
    for n, name in enumerate(SOURCES):
        tone(staged / f"{name}.mp3", 330 + 110 * n)
    hits: dict[str, int] = {}
    source, source_port = source_server(staged, hits)
    catalogue = {f"authorized_http:{key}": {"authorization": "lab tone", "stream": True, "persist": True,
                                            "url": f"http://127.0.0.1:{source_port}/{key}.mp3",
                                            "metadata": {"title": title, "artist": artist, "album": ""}}
                 for key, (title, artist) in SOURCES.items()}
    (temp / "sources.json").write_text(json.dumps(catalogue))

    container = f"requiem-lab-library-{secrets.token_hex(4)}"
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
        if not wait(lambda: httpx.get(f"{nd}/ping", timeout=2).status_code == 200):
            raise RuntimeError("Navidrome did not start")
        httpx.post(f"{nd}/auth/createAdmin", json={"username": "requiem-admin", "password": technical},
                   timeout=10).raise_for_status()

        trace = temp / "connect.trace"
        env = {"PATH": os.environ["PATH"], "REQUIEM_LISTEN": f"127.0.0.1:{app_port}", "REQUIEM_DATA_DIR": str(data),
               "REQUIEM_WEB_DIR": str(web), "MUSIC_DIR": str(music), "NAVIDROME_URL": nd + "/",
               "MUSIC_KEYS_DIR": str(keys), "MUSIC_COOKIE_SECURE": "false",
               "MUSIC_PUBLIC_ORIGIN": f"http://127.0.0.1:{app_port}", "MUSIC_SOURCES_FILE": str(temp / "sources.json"),
               "MUSIC_ALLOW_HTTP_SOURCES": "true", "MUSIC_EXTERNAL_PROVIDERS": "off", "MUSIC_FREE_SPACE_RESERVE_BYTES": "0"}
        server = subprocess.Popen(["strace", "-f", "-qq", "-e", "trace=connect", "-o", str(trace), str(binary)],
                                  env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        app = httpx.Client(base_url=f"http://127.0.0.1:{app_port}", timeout=120)
        if not wait(lambda: app.get("/health").status_code == 200, 20):
            raise RuntimeError("requiem-server did not start: " + server.stderr.read1(4000).decode())
        try:
            lab(app, report, music, hits,
                lambda: int(Path(f"/proc/{server.pid}/task/{server.pid}/children").read_text().split()[0]))
        except Exception as error:  # A crash is a failed run, reported with what passed before it.
            report.check("the lab ran to the end", False, f"{type(error).__name__}: {error}")
        children = Path(f"/proc/{server.pid}/task/{server.pid}/children").read_text().split()
        report.measures["server_memory_kb"] = memory(int(children[0]))
    finally:
        if server is not None:
            server.send_signal(signal.SIGTERM)  # strace forwards it to the server.
            try:
                server.wait(15)
            except subprocess.TimeoutExpired:
                server.kill()
        subprocess.run([*DOCKER, "rm", "-f", container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        source.shutdown()
    seen = connections(temp / "connect.trace")
    allowed = {f"inet:127.0.0.1:{nd_port}", f"inet:127.0.0.1:{source_port}"}
    report.measures["connect_destinations"] = seen
    report.check("server connects only to the configured Navidrome and source", set(seen) <= allowed, seen)
    shutil.rmtree(temp, ignore_errors=True)
    return report


def peak_kb(pid: int) -> int:
    """The process's peak resident memory so far (VmHWM, kB)."""
    line = next(x for x in Path(f"/proc/{pid}/status").read_text().splitlines() if x.startswith("VmHWM:"))
    return int(line.split()[1])


def lab(app: httpx.Client, report: Report, music: Path, hits: dict, server_pid) -> None:
    check = report.check

    def call(method, path, session=None, **kwargs):
        headers = {"x-session-id": session} if session else {}
        headers.update(kwargs.pop("headers", {}))
        return app.request(method, path, headers=headers, **kwargs)

    def sub(session, verb, **params):
        return call("GET", f"/api/library/{verb}", session, params=params).json()["subsonic-response"]

    check("setup is open on a fresh install", call("GET", "/api/setup").json().get("needsAdmin") is True)
    first = call("POST", "/api/setup/admin", json={"username": "ana", "password": "ana-lab-password"})
    check("first administrator created in Navidrome with a private library", first.status_code == 200, first.text[:200])
    ana = first.json()["sessionId"]
    made = call("POST", "/api/admin/accounts", ana, json={"username": "bruno", "password": "bruno-lab-password"})
    check("second account created", made.status_code == 200, made.text[:200])
    bruno = call("POST", "/api/login", json={"username": "bruno", "password": "bruno-lab-password"}).json()["sessionId"]

    saved = [call("POST", f"/api/sources/{key}/save", who).json() for key, who in
             (("cc-shared", ana), ("cc-own", ana), ("cc-shared", bruno), ("cc-other", bruno))]
    check("saves are indexed by a targeted scan", all(s == {"saved": True, "indexed": True} for s in saved), saved)
    check("a source saved by two libraries is downloaded once", hits.get("cc-shared.mp3") == 1, hits)
    store = [p for p in (music / ".store").iterdir()]
    links = sorted(os.stat(p).st_nlink for p in store)
    check("one stored copy per source, hard-linked into each library", links == [2, 2, 3], links)

    def titles(session):
        return sorted(s["title"] for s in sub(session, "search3", query="", songCount=50).get("searchResult3", {})
                      .get("song", []))
    check("ana sees only her library", titles(ana) == ["Compartida", "Propia"], titles(ana))
    check("bruno sees only his library", titles(bruno) == ["Ajena", "Compartida"], titles(bruno))
    ana_songs = {s["title"]: s for s in sub(ana, "search3", query="", songCount=50)["searchResult3"]["song"]}
    own = ana_songs["Propia"]["id"]
    foreign = sub(bruno, "getSong", id=own)
    check("bruno cannot read ana's song", foreign.get("status") == "failed", foreign.get("error"))
    # Navidrome 0.66.0 accepts a star on a song outside the person's libraries; it must not show anywhere.
    starred = sub(bruno, "star", id=own)
    report.measures["navidrome_star_of_foreign_song"] = starred.get("status")
    leak = [s["id"] for s in sub(bruno, "getStarred2").get("starred2", {}).get("song", [])]
    check("a foreign star never shows in bruno's favourites", own not in leak, leak)
    sneaky = call("GET", "/api/library/getSong", bruno, params={"id": own, "u": "ana", "p": "ana-lab-password"}).json()
    check("client credentials are replaced by the session's", sneaky["subsonic-response"].get("status") == "failed")

    # Saved sources keep no picture (0.X and 1.0 convert with -vn): give ana's album a folder cover.
    uid = call("GET", "/api/me", ana).json()["userId"]
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=teal:s=600x600",
                    "-frames:v", "1", str(music / uid / "Faro Sur" / "cover.jpg")], check=True)
    call("POST", "/api/rescan", ana)
    # Playlists: each person's stay private, and a foreign song id cannot be smuggled into one's own.
    mine = sub(ana, "createPlaylist", name="Mía", songId=[ana_songs["Compartida"]["id"], own])["playlist"]["id"]
    seen = [p["name"] for p in sub(bruno, "getPlaylists").get("playlists", {}).get("playlist", [])]
    check("bruno does not list ana's playlist", "Mía" not in seen, seen)
    check("bruno cannot open ana's playlist", sub(bruno, "getPlaylist", id=mine).get("status") == "failed")
    renamed = sub(bruno, "updatePlaylist", playlistId=mine, name="Tomada")
    deleted = sub(bruno, "deletePlaylist", id=mine)
    still = sub(ana, "getPlaylist", id=mine).get("playlist", {})
    check("bruno cannot rename or delete ana's playlist", still.get("name") == "Mía"
          and len(still.get("entry", [])) == 2, {"update": renamed.get("status"), "delete": deleted.get("status"),
                                                  "ana_sees": still.get("name")})
    smuggled = sub(bruno, "createPlaylist", name="Intento", songId=[own])["playlist"]["id"]
    entries = sub(bruno, "getPlaylist", id=smuggled).get("playlist", {}).get("entry", [])
    report.measures["navidrome_foreign_song_in_own_playlist"] = [e.get("title") for e in entries]
    check("a foreign song id never shows in bruno's own playlist", all(e.get("id") != own for e in entries),
          [e.get("title") for e in entries])

    # #79 against the real thing: edits keep repeats and order, membership follows them, the last song
    # can be removed, covers stay private and a mixed playlist exports its library songs.
    a, b = ana_songs["Compartida"]["id"], own

    def order():
        return [e["id"] for e in sub(ana, "getPlaylist", id=mine)["playlist"].get("entry", [])]

    def edit(expected, songs):
        return call("POST", f"/api/playlists/{mine}/edit", ana, json={"expected": expected, "songs": songs})

    first_edit = edit([a, b], [b, a, b])
    check("an edit keeps a repeated song and the order", (first_edit.status_code, order()) == (200, [b, a, b]),
          first_edit.text[:200])
    check("a stale second editor is told to reload", edit([a, b], [a]).status_code == 409)
    member = call("GET", "/api/playlists/membership", ana, params={"song": b}).json()
    check("membership names the playlist holding the song", member == {"favorite": False, "playlists": [mine]}, member)
    sub(ana, "star", id=a)
    held = call("GET", "/api/playlists/membership", ana, params={"song": a, "summary": "true"}).json()
    call("PUT", f"/api/playlists/{mine}/membership", ana, json={"song": b, "included": False})
    check("membership removal takes every copy of the song", order() == [a], order())
    after = call("GET", "/api/playlists/membership", ana, params={"song": b}).json()
    check("membership follows an edit and a favourite", held == {"saved": True} and after["playlists"] == [],
          {"held": held, "after": after})
    emptied = edit([a], [])
    check("the last song can be removed", (emptied.status_code, order()) == (200, []), emptied.text[:200])
    picture = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=c=orange:s=900x600",
                              "-frames:v", "1", "-f", "image2pipe", "-vcodec", "mjpeg", "-"],
                             check=True, capture_output=True).stdout
    uploaded = call("PUT", f"/api/playlist-covers/local/{mine}", ana, content=picture)
    token = uploaded.json().get("coverArt", "")
    listed = {p["id"]: p.get("coverArt") for p in sub(ana, "getPlaylists").get("playlists", {}).get("playlist", [])}
    image = call("GET", "/api/library/getCoverArt", ana, params={"id": token})
    check("a custom cover replaces Navidrome's in the playlist list", listed.get(mine) == token, listed)
    check("the custom cover is served to its owner only",
          image.status_code == 200 and image.headers.get("content-type") == "image/jpeg"
          and call("GET", "/api/library/getCoverArt", bruno, params={"id": token}).status_code == 404,
          image.status_code)
    # The worst cover accepted: 24 megapixels. Its decoding is the largest allocation of these routes.
    largest = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=6000x4000",
                              "-frames:v", "1", "-f", "image2pipe", "-vcodec", "mjpeg", "-q:v", "3", "-"],
                             check=True, capture_output=True).stdout
    before, started = peak_kb(server_pid()), time.monotonic()
    big = call("PUT", f"/api/playlist-covers/local/{mine}", ana, content=largest)
    report.measures["cover_24mp"] = {"upload_kb": len(largest) // 1024, "seconds": round(time.monotonic() - started, 2),
                                     "peak_before_kb": before, "peak_after_kb": peak_kb(server_pid())}
    check("a 24-megapixel cover is accepted", big.status_code == 200, big.text[:200])
    mix = call("POST", "/api/mixed-playlists", ana, json={"name": "Mezcla", "revision": 0, "items": [
        {"id": "7a2e1c40-0000-4000-8000-0000000000b1", "track": {"source": "navidrome", "source_id": a,
                                                                "title": "Compartida", "artist": "Bruma Clara"}},
        {"id": "7a2e1c40-0000-4000-8000-0000000000b2", "track": {"source": "youtube", "source_id": "lab-video",
                                                                "title": "Fuera", "artist": "Otro"}}]}).json()
    exported = call("POST", f"/api/mixed-playlists/{mix['id']}/export-navidrome", ana, json={"revision": 1}).json()
    copy = sub(ana, "getPlaylist", id=exported.get("playlistId", "")).get("playlist", {})
    check("a mixed playlist exports its library songs to Navidrome",
          (exported.get("exported"), exported.get("omitted"), copy.get("name"), [e["id"] for e in copy.get("entry", [])])
          == (1, 1, "Mezcla (local copy)", [a]), exported)

    covered: list[str] = []
    # The scan may still be refreshing the album when it reports done: wait for its cover id.
    wait(lambda: covered.extend(a["coverArt"] for a in sub(ana, "getAlbumList2", type="newest", size=10)
                                ["albumList2"]["album"] if a.get("coverArt")) or covered, 30)
    check("the album shows its folder cover", bool(covered))
    cover = covered[0] if covered else "missing"
    first_cover = call("GET", "/api/library/getCoverArt", ana, params={"id": cover, "size": 300})
    check("covers stream with an image type", first_cover.status_code == 200
          and first_cover.headers.get("content-type", "").startswith("image/"), first_cover.headers.get("content-type"))
    versioned = re.fullmatch(r"[a-z]{2}-[A-Za-z0-9]+_[0-9a-f]+", cover) is not None
    expected = "private, max-age=31536000, immutable" if versioned else "private, max-age=604800"
    report.measures["navidrome_album_cover_id"] = cover
    check("covers keep 0.X's caching for their id form", first_cover.headers.get("cache-control") == expected,
          {"id": cover, "versioned": versioned, "cache-control": first_cover.headers.get("cache-control")})
    etag = first_cover.headers.get("etag")
    again = call("GET", "/api/library/getCoverArt", ana, params={"id": cover, "size": 300},
                 headers={"if-none-match": etag or ""})
    check("a revalidated cover answers 304", etag is not None and again.status_code == 304,
          {"etag": etag, "status": again.status_code})
    grouped = call("GET", "/api/library/getAlbumList2", ana, params={"type": "newest"},
                   headers={"x-requiem-albums": "1"}).json()["subsonic-response"]["albumList2"]
    check("the album of singles is named", grouped.get("defaultAlbum") == "Singles")
    performers = [a["name"] for i in sub(ana, "requiemArtists")["artists"]["index"] for a in i["artist"]]
    check("the performer index lists ana's artists only", performers == ["Faro Sur"], performers)

    # Listening history: a library song is described by Navidrome itself; nothing else is asked.
    now = int(time.time())
    song = ana_songs["Compartida"]
    play = {"id": "7a2e1c40-0000-4000-8000-0000000000aa", "started_at": now - 60, "listened_seconds": 25,
            "track": {"source": "navidrome", "source_id": song["id"], "title": "Otro título", "artist": "Faro Sur",
                      "duration": song.get("duration") or 40}}
    first_play = call("POST", "/api/listening/events", ana, json=play)
    again = call("POST", "/api/listening/events", ana, json=play)
    check("a play is kept once and its retry is a duplicate", (first_play.status_code, again.json())
          == (202, {"accepted": True, "duplicate": True}), first_play.text[:200])
    stats = call("GET", "/api/listening/summary", ana, params={"period": "week", "tz": "Europe/Madrid"}).json()
    check("the summary uses Navidrome's description of the song",
          stats["count"] == 1 and stats["songs"][0]["name"] == "Compartida", stats.get("songs"))
    check("another account's summary stays empty",
          call("GET", "/api/listening/summary", bruno, params={"period": "week"}).json()["count"] == 0)

    shared = call("DELETE", f"/api/track/{ana_songs['Compartida']['id']}", ana)
    check("a song another library has is kept (423)", shared.status_code == 423, shared.text[:200])
    removed = call("DELETE", f"/api/track/{own}", ana)
    check("ana removes her own song", removed.status_code == 200 and removed.json() == {"ok": True}, removed.text[:200])
    check("removal reaches Navidrome and the store", titles(ana) == ["Compartida"]
          and sorted(os.stat(p).st_nlink for p in (music / ".store").iterdir()) == [2, 3], titles(ana))
    bruno_takes = call("DELETE", f"/api/track/{own}", bruno)
    check("bruno cannot remove ana's songs", bruno_takes.status_code == 404, bruno_takes.status_code)
    scan = call("POST", "/api/rescan", bruno)
    check("a person's scan runs as the technical administrator", scan.json() in ({"status": "done"},
          {"status": "requested"}), scan.text[:200])
    call("POST", "/api/logout", bruno)
    check("a revoked session gets nothing", call("GET", "/api/library/getAlbumList2", bruno).status_code == 401)


def main(argv: list[str]) -> int:
    binary = Path(argv[0] if argv else ROOT / "target/debug/requiem-server").resolve()
    report = run(binary)
    print(json.dumps({"checks": report.checks, "measures": report.measures}, indent=1, ensure_ascii=False))
    return 1 if report.failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

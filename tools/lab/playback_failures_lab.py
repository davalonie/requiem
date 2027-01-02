"""What a song that cannot be had costs, over real HTTP connections to the built server.

    cargo build --locked -p requiem-server
    ../../.venv/bin/python playback_failures_lab.py [path/to/requiem-server] [--helper path/to/server/helper]

Everything is local and fictitious: the fake Navidrome of tests/reference, a provider that refuses every song with
yt-dlp's own words (`failing_provider.py`) and a loopback server as an administrator-authorised source. The routes'
own tests call the router without a socket, where a body always ends the same way; here hyper lets go of it as it does
with Caddy, which is what the log line of each request is about.

`--client` asks as an Android app would. `1.0.0-rc.3`: Media3's four tries of any status, and the whole again after 2, 5
and 10 seconds for a 5xx. `now`: nothing again for a 4xx (but 408 and 429), and at most four requests in all.
Prints the measures and the checks as JSON, with the server's own lines, and exits non-zero when a check fails.
"""
from __future__ import annotations

import argparse
import http.client
import http.server
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import httpx
from library_lab import ROOT, Report, wait

sys.path.insert(0, str(ROOT / "tests" / "reference"))
# The harness stops the server's clock, which these labs undo below: any file will do as its library.
os.environ.setdefault("REQUIEM_FAKETIME_LIB", __file__)
from harness import rust, world

SONG = 3 * 1024 * 1024
TEMPORARY = {408, 429}


class Media(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_GET(self):
        start, _, end = self.headers.get("range", "bytes=0-").removeprefix("bytes=").partition("-")
        start, end = int(start), min(int(end or SONG - 1), SONG - 1)
        self.send_response(206)
        for name, value in {"content-type": "audio/mp4", "content-length": end - start + 1,
                            "content-range": f"bytes {start}-{end}/{SONG}"}.items():
            self.send_header(name, str(value))
        self.end_headers()
        self.wfile.write(b"\x07" * (end - start + 1))


class Lab:
    def __init__(self, binary: Path, helper: Path, temp: Path):
        self.navidrome = rust._Navidrome(world.navidrome())
        threading.Thread(target=self.navidrome.serve_forever, daemon=True).start()
        media = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Media)
        threading.Thread(target=media.serve_forever, daemon=True).start()
        self.extractions, self.log = temp / "extractions", temp / "server.log"
        self.extractions.touch()
        launcher, sources = temp / "helper.py", temp / "sources.json"
        launcher.write_text("import os, runpy, sys\n"
                            f"os.environ.update(REQUIEM_HELPER_EXTRA='failing_provider', REQUIEM_FAILING_LOG={str(self.extractions)!r})\n"
                            f"sys.path.insert(0, {str(ROOT / 'tools/lab')!r})\n"
                            f"runpy.run_path({str(helper / 'requiem_helper.py')!r}, run_name='__main__')\n")
        sources.write_text(json.dumps({"authorized_http:whole": {
            "authorization": "fixture", "stream": True, "url": f"http://127.0.0.1:{media.server_port}/whole",
            "metadata": {"artist": "Faro Sur", "title": "Marejada"}}}))
        self.server = rust.Server(binary, temp, f"http://127.0.0.1:{self.navidrome.server_port}/")
        for name in ("LD_PRELOAD", "FAKETIME_TIMESTAMP_FILE", "FAKETIME_NO_CACHE", "FAKETIME_DONT_FAKE_MONOTONIC"):
            self.server.env.pop(name)
        self.server.env.update(REQUIEM_HELPER_SCRIPT=str(launcher), REQUIEM_HELPER_PYTHON=sys.executable,
                               MUSIC_YOUTUBE_CAPABILITIES="stream", MUSIC_SOURCES_FILE=str(sources),
                               MUSIC_ALLOW_HTTP_SOURCES="true")
        with open(self.log, "wb") as out:
            self.process = subprocess.Popen([str(binary)], env=self.server.env, stdout=out, stderr=out)
        if not wait(lambda: httpx.get(f"{self.server.base}/health").status_code == 200, 20):
            raise RuntimeError(self.log.read_text()[-3000:])
        login = httpx.post(f"{self.server.base}/api/login", json={"username": "ana", "password": world.PASSWORDS["ana"]})
        self.headers = {"X-Session-Id": login.raise_for_status().json()["sessionId"]}

    def stop(self):
        self.process.terminate()
        self.process.wait(10)
        self.navidrome.shutdown()

    def get(self, path: str, **headers) -> httpx.Response:
        return httpx.get(self.server.base + path, headers={**self.headers, **headers}, timeout=90)

    def extracted(self, video: str) -> int:
        return self.extractions.read_text().split().count(video)

    def lines(self, since: int = 0) -> list[str]:
        """What the server wrote from `since`, once it has nothing more to say about what ended."""
        time.sleep(0.4)
        return [line for line in self.log.read_text()[since:].splitlines() if "requiem." in line]

    def here(self) -> int:
        time.sleep(0.4)
        return len(self.log.read_text())


def published(lab: Lab, video: str) -> list[tuple[float, int]]:
    """The requests of the 1.0.0-rc.3 app for one song that fails: (second, status) of each."""
    began, seen = time.monotonic(), []
    for pause in (0, 2, 5, 10):  # PlaybackRecovery prepares the song again.
        time.sleep(pause)
        for wait_s in (0, 0, 1, 2):  # Media3's own tries.
            time.sleep(wait_s)
            seen.append((round(time.monotonic() - began, 1), lab.get(f"/api/preview/{video}").status_code))
        if seen[-1][1] < 500 and seen[-1][1] not in TEMPORARY:
            break
    return seen


def now(lab: Lab, video: str) -> list[tuple[float, int]]:
    """The same with one policy for both: a 4xx is final, anything else gets four requests in all."""
    began, seen = time.monotonic(), []
    for attempt, pause in enumerate((0, 1, 2, 5), 1):
        time.sleep(pause)
        status = lab.get(f"/api/preview/{video}", **{"X-Requiem-Intento": str(attempt)}).status_code
        seen.append((round(time.monotonic() - began, 1), status))
        if status < 500 and status not in TEMPORARY:
            break
    return seen


def fields(line: str) -> dict:
    return dict(re.findall(r"(\w+)=(\S+)", line))


def asker(lab: Lab, report: Report):
    def status(name, video, expected, retry=None):
        answer = lab.get(f"/api/preview/{video}")
        after = answer.headers.get("retry-after")
        ok = answer.status_code == expected and (retry is None or after is not None and retry[0] <= int(after) <= retry[1])
        report.check(name, ok, {"status": answer.status_code, "retryAfter": after, "id": answer.headers.get("x-requiem-id")})
        return answer

    return status


def gone(lab: Lab, report: Report, client) -> None:
    """One song that is gone, asked for as the app does, and the other reasons for 410."""
    status = asker(lab, report)
    start = lab.here()
    seen = client(lab, "gone0000001")
    report.measures["a song that is gone"] = {"requests": len(seen), "seconds": seen[-1][0], "statuses": sorted({s for _, s in seen}),
                                              "at": [t for t, _ in seen], "extractions": lab.extracted("gone0000001"),
                                              "lines": lab.lines(start)}
    report.check("a song that is gone is 410", {s for _, s in seen} == {410})
    for name, video in {"a private video": "priv0000001", "an age limit": "ages0000001", "not in this country": "land0000001"}.items():
        status(f"{name} is 410", video, 410)


def passing(lab: Lab, report: Report, client) -> None:
    """A passing failure, as the app asks for it: how many requests and for how long."""
    seen = client(lab, "netw0000001")
    report.measures["a passing failure"] = {"requests": len(seen), "seconds": seen[-1][0], "statuses": sorted({s for _, s in seen}),
                                            "extractions": lab.extracted("netw0000001")}
    report.check("a passing failure is 503", {s for _, s in seen} == {503})
    # Ten at once: one extraction, whatever the answer is.
    for name, video, expected in (("gone", "gone0000010", 410), ("a passing failure", "netw0000010", 503)):
        with ThreadPoolExecutor(10) as pool:
            answers = list(pool.map(lambda _, v=video: lab.get(f"/api/preview/{v}").status_code, range(10)))
        report.check(f"ten at once, {name}: one extraction", lab.extracted(video) == 1 and set(answers) == {expected},
                     {"extractions": lab.extracted(video), "statuses": sorted(set(answers))})
    before = lab.extracted("netw0000010")
    lab.get("/api/preview/netw0000010")
    report.check("a passing failure is not remembered", lab.extracted("netw0000010") == before + 1)


def others(lab: Lab, report: Report, client) -> None:
    status = asker(lab, report)
    status("something never seen is 502", "oddo0000001", 502)
    status("and for a minute it is not asked again", "oddo0000001", 502)
    report.check("one extraction of it", lab.extracted("oddo0000001") == 1)
    status("a helper that dies is 503", "dead0000001", 503)
    began, start = time.monotonic(), lab.here()
    status("an extraction that takes too long is 504", "slow0000001", 504)
    report.measures["the limit for starting to answer, in seconds"] = round(time.monotonic() - began, 1)
    report.check("and its line says so", any(fields(li).get("outcome") == "timeout" for li in lab.lines(start)), lab.lines(start))


def transfers(lab: Lab, report: Report, client) -> None:
    """What the line says of a transfer that did start."""
    def transfer(name, outcome, ask):
        begun = lab.here()
        ask()
        lines = [li for li in lab.lines(begun) if "requiem.playback" in li]
        report.check(f"{name}: {outcome}", [fields(li).get("outcome") for li in lines] == [outcome], lines)

    def leave():
        connection = http.client.HTTPConnection(lab.server.base.removeprefix("http://"))
        connection.request("GET", "/api/external/whole", headers=lab.headers)
        connection.getresponse().read(100_000)
        connection.sock.close()
        connection.close()
        time.sleep(0.5)

    transfer("a whole song", "complete", lambda: lab.get("/api/external/whole"))
    transfer("its last bytes", "complete", lambda: lab.get("/api/external/whole", Range=f"bytes={SONG - 1000}-"))
    transfer("one left half way", "client-closed", leave)
    transfer("a range past its end", "bad-range", lambda: lab.get("/api/external/whole", Range=f"bytes={SONG}-"))
    lab.get("/api/preview/gone0000001")
    transfer("one that is gone", "unavailable", lambda: lab.get("/api/preview/gone0000001"))


def limit(kind: str):
    """A limit of the provider stops every extraction, of this song and the rest."""
    def check(lab: Lab, report: Report, client) -> None:
        status = asker(lab, report)
        status(f"{kind}: what is gone", "gone0000001", 410)
        status(f"{kind}: 503 and when to come back", f"{kind}0000001", 503, (50, 60))
        answer = status(f"{kind}: meanwhile nothing else is extracted", "gone0000020", 503, (1, 60))
        report.check(f"{kind}: not even once", lab.extracted("gone0000020") == 0)
        status(f"{kind}: what was known to be gone still is", "gone0000001", 410)
        if kind == "bots":  # The end of the pause is the same for the three.
            time.sleep(int(answer.headers.get("retry-after", 0)) + 1)
            status("when that time is over it goes on", "gone0000020", 410)

    return check


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", nargs="?", default=ROOT / "target/debug/requiem-server", type=Path)
    parser.add_argument("--helper", default=ROOT / "server/helper", type=Path)
    parser.add_argument("--client", choices=("1.0.0-rc.3", "now"), default="now")
    args = parser.parse_args()
    report, client = Report(), published if args.client == "1.0.0-rc.3" else now

    def run(group):
        # A server each: a limit stops the extractions of everybody in its own.
        with tempfile.TemporaryDirectory(prefix=rust.guard.TEMP_PREFIX) as temp:
            lab = Lab(args.binary.resolve(), args.helper.resolve(), Path(temp))
            try:
                group(lab, report, client)
                log = lab.log.read_text()
                private = re.search(r"https?://|gone0000|youtu", log) or lab.headers["X-Session-Id"] in log
                report.check("no address, session or video in the log", not private)
            finally:
                lab.stop()

    groups = [gone, passing, others, transfers, *map(limit, ("bots", "rate", "capt"))]
    with ThreadPoolExecutor(len(groups)) as pool:
        list(pool.map(run, groups))
    print(json.dumps({"measures": report.measures, "checks": report.checks}, indent=2, ensure_ascii=False))
    return 1 if report.failed else 0


if __name__ == "__main__":
    sys.exit(main())

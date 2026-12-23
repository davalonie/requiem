"""A made-up YouTube Music for timing large imports (#85): the same songs, waits and failures for
0.X and for 1.0, with no network. `import_scale.py` starts both servers with it:

- 1.0 loads it into its helper (REQUIEM_HELPER_EXTRA=fake_provider, see requiem_helper.py);
- 0.X runs as `uvicorn fake_provider:app`, with its search and download replaced.

Everything follows from a song's number, so nothing has to be shared but the environment:
REQUIEM_FAKE_AUDIO (folder with the prepared audio), REQUIEM_FAKE_LOG (one line per call) and, to
look at something else than time, REQUIEM_FAKE_WAITS (seconds of a search and of a download).
"""
from __future__ import annotations

import fcntl
import os
import shutil
import sys
import time
from pathlib import Path

SEARCH_S, DOWNLOAD_S = (float(v) for v in os.environ.get("REQUIEM_FAKE_WAITS", "0.12,0.40").split(","))
SYLLABLES = ["ba", "ce", "di", "fo", "gu", "la", "me", "ni", "po", "ru", "sa", "te", "vi", "zo", "ña", "ke"]
LENGTHS = [150 + 3 * n for n in range(40)]  # seconds
OTHER = {"fakA": 9, "fakB": -9, "fakL": 30, "fake": 0}  # how much longer each kind of recording is


def word(n: int, size: int) -> str:
    out = ""
    for _ in range(size):
        n, r = divmod(n, len(SYLLABLES))
        out += SYLLABLES[r]
    return out.capitalize()


def kind(n: int) -> str:
    """What happens to position n of a list. Out of every 100: 10 repeated, 10 already in the library,
    5 nowhere, 5 with several recordings, 5 without album or length, 2 refused once, 1 withdrawn."""
    if n % 10 == 9:
        return "repeated"
    if n % 10 == 5:
        return "library"
    if n % 20 == 3:
        return "missing"
    if n % 20 == 7:
        return "ambiguous"
    if n % 20 == 11:
        return "incomplete"
    if n % 50 == 12:
        return "blip"
    if n % 100 == 16:
        return "gone"
    return "plain"


def song(n: int) -> dict:
    if kind(n) == "repeated":
        n -= 1
    # Mixed before it is written as a word, so that neighbours do not look alike.
    return {"n": n, "title": f"{word(n * 40503 % 65536, 4)} del norte", "artist": f"{word(n // 12 * 2654 % 4096, 3)} Trío",
            "album": f"Disco {word(n // 12 * 1337 % 4096, 3)}", "duration": LENGTHS[n % len(LENGTHS)],
            "video": f"fake{n:07d}"}


def rows(count: int, only: str | None = None) -> list[list]:
    """An owner's export with the first `count` positions, or with those of one kind."""
    out = []
    for n in range(count):
        if only and kind(n) != only:
            continue
        s, bare = song(n), kind(n) == "incomplete"
        out.append([s["title"], s["artist"], "" if bare else s["album"], "" if bare else s["duration"] * 1000])
    return out


def note(what: str) -> None:
    with open(os.environ["REQUIEM_FAKE_LOG"], "a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.write(what + "\n")


def times(what: str) -> int:
    with open(os.environ["REQUIEM_FAKE_LOG"]) as f:
        return f.read().split("\n").count(what)


_by_title: dict[str, int] = {}


def find(query: str, limit: int) -> list[dict]:
    if not _by_title:
        _by_title.update({song(n)["title"].split()[0].casefold(): song(n)["n"] for n in range(5000)})
    note("search")
    time.sleep(SEARCH_S)
    n = next((_by_title[w] for w in query.casefold().replace('"', "").split() if w in _by_title), None)
    if n is None or kind(n) == "missing":
        return []
    s = song(n)

    def entry(video, title=s["title"], channel=s["artist"], album=s["album"]):
        return {"videoId": video, "title": title, "channel": channel, "duration": length(video),
                "thumbnail": None, "album": album}

    if kind(n) == "ambiguous":  # near in length to none, so a person has to say
        return [entry(f"fakA{n:07d}", album="Directo"), entry(f"fakB{n:07d}", album="Maqueta")][:limit]
    return [entry(s["video"]), entry(f"fakL{n:07d}", s["title"] + " (En directo)")][:limit]


def length(video: str) -> int:
    return song(int(video[4:]))["duration"] + OTHER[video[:4]]


def fetch(video: str, folder: str, check) -> str:
    """The prepared audio of a recording, as `audio.m4a` in `folder`; raises RuntimeError when refused."""
    note("download " + video)
    end = time.monotonic() + DOWNLOAD_S
    while time.monotonic() < end:
        check()
        time.sleep(0.02)
    n = int(video[4:])
    if kind(n) == "gone":
        raise RuntimeError("Video unavailable")
    if kind(n) == "blip" and times("download " + video) == 1:
        raise RuntimeError("HTTP Error 503: Service Unavailable")
    target = os.path.join(folder, "audio.m4a")
    shutil.copyfile(os.path.join(os.environ["REQUIEM_FAKE_AUDIO"], f"{length(video)}.m4a"), target)
    return target


def register(op, Job, Failure):
    """1.0: replaces the helper's operations."""
    @op("search")
    def search(job, args):
        job.check()
        return find(args["query"], args["limit"])

    @op("download")
    def download(job, args):
        job.progress({"stage": "download"})
        try:
            fetch(args["videoId"], args["dir"], job.check)
        except RuntimeError as exc:
            # In the helper's own words, which the server reads.
            reason, retry = sys.modules["__main__"].describe(exc)
            raise Failure("transient" if retry else "unavailable", reason, retry) from None
        return {"file": "audio.m4a", "thumbnail": None, "credits": None,
                "metadata": {"album": None, "artists": [], "albumArtist": None,
                             "duration": length(args["videoId"])}}


def __getattr__(name):
    """0.X: `app`, with the two functions that reach YouTube replaced."""
    if name != "app":
        raise AttributeError(name)
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "middleware"))
    from main import app
    from services import ytdlp_service
    from yt_dlp.utils import DownloadError

    def staged(video_id, artist, title, source="youtube", cancel_check=None, music_dir=None):
        def check():
            if cancel_check and cancel_check():
                raise ytdlp_service.DownloadCancelled("cancelled by user")
        try:
            return fetch(video_id, music_dir, check), {"duration": length(video_id)}
        except RuntimeError as exc:
            raise DownloadError(str(exc)) from None

    ytdlp_service.search = lambda query, limit=10, source="youtube_music": find(query, limit)
    ytdlp_service._download_staged = staged
    return app

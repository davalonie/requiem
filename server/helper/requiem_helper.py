"""Requiem's Python helper (#81): yt-dlp (and later ytmusicapi), nothing else.

The Rust server starts this process, sends it work, cancels it and stops it. It speaks
protocol 1: one JSON object per line on stdin and stdout.

    -> {"id": 7, "op": "resolve", "args": {...}}   run an operation
    -> {"cancel": 7}                                 stop it at its next check
    -> {"shutdown": true}                            cancel everything and exit
    <- {"hello": {"protocol": 1, "pid": 123}}       once, when ready
    <- {"id": 7, "progress": {...}}                  any number of times
    <- {"id": 7, "result": ...}                      or
    <- {"id": 7, "error": {"kind": ..., "message": ..., "retryable": ...}}

It never receives an account: Rust decides who may ask for what. Its temporary files go to
TMPDIR, a folder Rust gives each instance and removes when the instance ends. Provider
messages can hold signed URLs, cookies or paths, so errors carry a short description instead.
"""

import importlib
import json
import os
import re
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

PROTOCOL = 1
VIDEO_ID = re.compile(r"^[A-Za-z0-9_-]{11}$")


class Cancelled(Exception):
    pass


class Failure(Exception):
    def __init__(self, kind, message, retryable=False):
        super().__init__(message)
        self.kind, self.message, self.retryable = kind, message, retryable


class Job:
    def __init__(self, ident, send):
        self.id, self._send = ident, send
        self.cancelled = threading.Event()

    def progress(self, value):
        self._send({"id": self.id, "progress": value})

    def check(self):
        if self.cancelled.is_set():
            raise Cancelled()


OPS = {}


def op(name):
    def register(function):
        OPS[name] = function
        return function

    return register


def describe(exc):
    """A short reason and whether a retry may help, as 0.X's describe_error and is_retryable."""
    low = str(exc).lower()
    if any(s in low for s in ("confirm your age", "verify your age", "inappropriate for some", "sure you're an adult")):
        return "age-restricted", False
    if "not a bot" in low:
        return "bot check", False
    if "private video" in low:
        return "private video", False
    if any(s in low for s in ("requested format is not available", "no video formats", "no audio")):
        return "no audio format", False
    if any(s in low for s in ("video unavailable", "is not available", "no longer available", "has been removed")):
        return "video unavailable", False
    if "sign in" in low or "members-only" in low:
        return "requires sign-in", False
    if "http error 403" in low or "forbidden" in low:
        return "blocked by the provider", True
    if any(s in low for s in ("timed out", "timeout", "connection", "temporarily", "503", "500",
                              "unable to download", "unable to extract", "nsig", "signature", "fragment")):
        return "provider unreachable", True
    return "source unavailable or unsupported", False


@op("version")
def version(job, args):
    try:
        from yt_dlp.version import __version__ as ytdlp
    except ImportError:
        ytdlp = None
    return {"protocol": PROTOCOL, "python": sys.version.split()[0], "ytDlp": ytdlp}


class Resolver:
    """One long-lived extractor (0.X `_StreamResolver`): a fresh one per song repeats the
    provider's start-up work, about 1.7 s against 0.9 s. Replaced after a failure and after
    20 minutes so that refreshed cookies are read."""

    REUSE_SECONDS = 20 * 60
    OPTS = {"quiet": True, "no_warnings": True, "noconfig": True, "noprogress": True,
            "format": "bestaudio[ext=m4a]/bestaudio", "noplaylist": True, "cachedir": False}

    def __init__(self):
        self.lock = threading.Lock()
        self.ydl, self.born = None, 0.0

    def close(self):
        ydl, self.ydl = self.ydl, None
        if ydl is not None:
            try:
                ydl.close()
            except Exception:  # Closing a broken extractor must not hide the first error.
                pass

    def resolve(self, video):
        from yt_dlp import YoutubeDL

        with self.lock:
            if self.ydl is None or time.monotonic() - self.born > self.REUSE_SECONDS:
                self.close()
                opts = dict(self.OPTS)
                cookies = os.environ.get("REQUIEM_HELPER_COOKIES")
                if cookies and os.path.isfile(cookies):
                    # yt-dlp rewrites its cookie file: give it a private copy in TMPDIR.
                    copy = os.path.join(os.environ.get("TMPDIR", "/tmp"), "cookies.txt")
                    with open(cookies, "rb") as src, open(copy, "wb") as dst:
                        dst.write(src.read())
                    opts["cookiefile"] = copy
                self.ydl, self.born = YoutubeDL(opts), time.monotonic()
            try:
                return self.ydl.extract_info(f"https://www.youtube.com/watch?v={video}", download=False)
            except BaseException:
                self.close()  # Never reuse an extractor that just failed.
                raise


_resolver = Resolver()


@op("resolve")
def resolve(job, args):
    video = args.get("videoId")
    if not isinstance(video, str) or not VIDEO_ID.fullmatch(video):
        raise Failure("invalid", "videoId must be 11 characters")
    job.check()
    try:
        info = _resolver.resolve(video)
    except Exception as exc:
        reason, retryable = describe(exc)
        raise Failure("unavailable" if not retryable else "transient", reason, retryable) from None
    if not info:
        raise Failure("unavailable", "no information", False)
    chosen = (info.get("requested_formats") or [info])[0]
    url = chosen.get("url")
    if not isinstance(url, str):
        raise Failure("unavailable", "no audio format", False)
    expires = re.search(r"[?&]expire=(\d+)", url)
    return {
        "url": url,
        "headers": {k: v for k, v in (chosen.get("http_headers") or {}).items() if isinstance(v, str)},
        "expires": int(expires.group(1)) if expires else None,
        "ext": chosen.get("ext"),
        "abr": chosen.get("abr"),
        "duration": info.get("duration"),
    }


def main():
    # Extra operations for the server's own tests (fake_ops.py); never in production.
    for module in filter(None, os.environ.get("REQUIEM_HELPER_EXTRA", "").split(",")):
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        importlib.import_module(module).register(op, Job, Failure)

    # The protocol moves to descriptors children do not inherit (os.dup gives non-inheritable
    # ones): a child left behind, such as ffmpeg, must not keep Rust's pipes open, or a crash
    # would never show as the end of the output. Descriptors 0 and 1 become /dev/null and
    # stderr, so that printing libraries cannot corrupt the protocol either.
    out = os.fdopen(os.dup(1), "w", encoding="utf-8")
    source = os.fdopen(os.dup(0), "r", encoding="utf-8")
    null = os.open(os.devnull, os.O_RDONLY)
    os.dup2(null, 0)
    os.dup2(2, 1)
    os.close(null)
    sys.stdout = sys.stderr
    write_lock = threading.Lock()

    def send(message):
        line = json.dumps(message, ensure_ascii=False, separators=(",", ":"))
        with write_lock:
            out.write(line + "\n")
            out.flush()

    jobs = {}
    jobs_lock = threading.Lock()
    pool = ThreadPoolExecutor(max_workers=max(1, int(os.environ.get("REQUIEM_HELPER_WORKERS", "3"))))

    def run(job, name, args):
        try:
            function = OPS.get(name)
            if function is None:
                raise Failure("invalid", f"unknown operation {name}")
            job.check()
            send({"id": job.id, "result": function(job, args if isinstance(args, dict) else {})})
        except Cancelled:
            send({"id": job.id, "error": {"kind": "cancelled", "message": "cancelled", "retryable": False}})
        except Failure as f:
            send({"id": job.id, "error": {"kind": f.kind, "message": f.message, "retryable": f.retryable}})
        except Exception as exc:  # One failed operation must never end the helper.
            reason, retryable = describe(exc)
            send({"id": job.id, "error": {"kind": "failed", "message": reason, "retryable": retryable}})
        finally:
            with jobs_lock:
                jobs.pop(job.id, None)

    send({"hello": {"protocol": PROTOCOL, "pid": os.getpid()}})
    for line in source:
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if not isinstance(message, dict):
            continue
        if message.get("shutdown"):
            break
        if "cancel" in message:
            with jobs_lock:
                job = jobs.get(message["cancel"])
            if job:
                job.cancelled.set()
            continue
        ident = message.get("id")
        if not isinstance(ident, int):
            continue
        job = Job(ident, send)
        with jobs_lock:
            jobs[ident] = job
        pool.submit(run, job, message.get("op"), message.get("args"))
    # stdin closed or shutdown: cancel what runs, let it answer, and exit.
    with jobs_lock:
        for job in jobs.values():
            job.cancelled.set()
    pool.shutdown(wait=True, cancel_futures=True)


if __name__ == "__main__":
    main()

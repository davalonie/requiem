"""Operations for the server's helper tests (REQUIEM_HELPER_EXTRA=fake_ops). Never loaded in
production: they sleep, crash, leave a child process or a temporary file on purpose."""

import json
import os
import subprocess
import time


def register(op, Job, Failure):
    @op("echo")
    def echo(job, args):
        return args

    @op("sleep")
    def sleep(job, args):
        """Sleeps `ms`, checking for cancellation every 10 ms and reporting progress."""
        end = time.monotonic() + args.get("ms", 0) / 1000
        step = 0
        while time.monotonic() < end:
            job.check()
            time.sleep(0.01)
            step += 1
            if step % 10 == 0:
                job.progress({"step": step})
        return {"slept": args.get("ms", 0), "tag": args.get("tag")}

    @op("crash")
    def crash(job, args):
        os._exit(3)

    @op("child")
    def child(job, args):
        """Starts a long child, as yt-dlp starts ffmpeg, and reports its pid."""
        proc = subprocess.Popen(["sleep", "600"])
        job.progress({"child": proc.pid})
        while True:
            job.check()
            time.sleep(0.01)

    @op("tempfile")
    def tempfile(job, args):
        path = os.path.join(os.environ["TMPDIR"], "partial.m4a")
        with open(path, "wb") as f:
            f.write(b"\0" * 1024)
        return {"path": path}

    @op("fail")
    def fail(job, args):
        raise Failure("transient", "provider unreachable", True)

    @op("peak")
    def peak(job, args):
        for line in open("/proc/self/status"):
            if line.startswith("VmHWM:"):
                return {"kb": int(line.split()[1])}
        return {"kb": None}

    if os.environ.get("REQUIEM_HELPER_FAKE_MUSIC") == "1":
        music(op, Failure)
    if os.environ.get("REQUIEM_HELPER_FAKE_DOWNLOAD") == "1":
        downloads(op, Failure)
    if os.environ.get("REQUIEM_HELPER_FAKE_RESOLVE") != "1":
        return
    resolved = {"count": 0, "session": 1}

    @op("resolve")
    def resolve(job, args):
        """Stands in for yt-dlp: a URL that names the session and how many resolutions this helper made."""
        resolved["count"] += 1
        resolved["session"] += bool(args.get("refused"))
        time.sleep(0.05)
        for start, kind, message, retryable in (
                ("gone", "unavailable", "video unavailable", False), ("bad", "transient", "provider unreachable", True),
                ("limit", "limited", "rate limited", True),
                ("odd", "unknown", "source unavailable or unsupported", False)):
            if args["videoId"].startswith(start):
                raise Failure(kind, message, retryable)
        expires = int(time.time()) + 6 * 3600
        # The server's audio tests serve the media themselves (REQUIEM_HELPER_FAKE_MEDIA).
        base = os.environ.get("REQUIEM_HELPER_FAKE_MEDIA", "https://fixture.invalid")
        if args["videoId"].startswith("evil"):
            base = "https://media.example.org"
        return {"url": f"{base}/{args['videoId']}?expire={expires}&session={resolved['session']}&n={resolved['count']}",
                "headers": {"User-Agent": "fixture"}, "expires": expires, "ext": "m4a"}

    @op("resolves")
    def resolves(job, args):
        return {"n": resolved["count"]}


def music(op, Failure):
    """YouTube Music answers without a network or ytmusicapi (REQUIEM_HELPER_FAKE_MUSIC=1), for
    the server's route tests. The real operations are compared with 0.X in
    test_helper_parity.py. Each answer counts the provider calls made so far."""
    calls = {"n": 0}

    def called():
        calls["n"] += 1
        return calls["n"]

    def song(query, n):
        return {"videoId": f"vid{n:08d}", "title": f"{query} {n}", "channel": "Ola Lenta",
                "duration": 200, "thumbnail": None, "album": "Costa", "call": calls["n"]}

    @op("search")
    def search(job, args):
        query = args["query"]
        called()
        # A catalogue of answers by query (REQUIEM_HELPER_FAKE_SEARCH): a list of results, or
        # {"sleep": seconds, "results": [...]} for a search that takes a while.
        catalogue = os.environ.get("REQUIEM_HELPER_FAKE_SEARCH")
        if catalogue:
            with open(catalogue) as f:
                known = json.load(f)
            if query in known:
                answer = known[query]
                if isinstance(answer, dict):
                    end = time.monotonic() + answer.get("sleep", 0)
                    while time.monotonic() < end:
                        job.check()
                        time.sleep(0.01)
                    answer = answer.get("results", [])
                return answer[:args["limit"]]
        if query == "falla":
            raise Failure("transient", "provider unreachable", True)
        if query == "lento":
            for _ in range(2000):
                job.check()
                time.sleep(0.01)
        if query == "nada":
            return []
        return [song(f"{args['source']}:{query}", n) for n in range(args["limit"])]

    @op("search_artists")
    def search_artists(job, args):
        n = called()
        return [{"channelId": f"UC{i}", "name": args["query"], "thumbnail": None, "subscribers": "",
                 "call": n} for i in range(args["limit"])]

    # The operations about several at once (#51) read the catalogue's "credits:<videoId>", "songs of:<query>",
    # "named:<name>" and "page:<channelId>"; an entry that is null, or "down": true, is no answer. Each call is a line of
    # REQUIEM_HELPER_FAKE_MUSIC_LOG, and nothing is in the catalogue by default.
    def several(prefix, items, empty):
        called()
        log, catalogue = os.environ.get("REQUIEM_HELPER_FAKE_MUSIC_LOG"), os.environ.get("REQUIEM_HELPER_FAKE_SEARCH")
        if log:
            with open(log, "a") as f:
                f.write(prefix + " " + " | ".join(items) + "\n")
        known = {}
        if catalogue:
            with open(catalogue) as f:
                known = json.load(f)
        return {item: None if known.get("down") else known.get(f"{prefix}:{item}", empty) for item in items}

    @op("credits")
    def credits(job, args):
        return several("credits", args["videoIds"], [])

    @op("song_credits")
    def song_credits(job, args):
        return several("songs of", args["queries"], [])

    @op("artists_named")
    def artists_named(job, args):
        return several("named", args["names"], [])

    @op("artist_pages")
    def artist_pages(job, args):
        return several("page", args["channelIds"], {"artist": False})

    @op("radio")
    def radio(job, args):
        called()
        # The catalogue's "radio:<videoId>" entry, or no radio.
        catalogue = os.environ.get("REQUIEM_HELPER_FAKE_SEARCH")
        if catalogue:
            with open(catalogue) as f:
                return json.load(f).get("radio:" + args["videoId"], [])
        return []

    def page(key, empty):
        """The catalogue's own answer for a page ("artist:<channelId>",
        "songs:<channelId>", "album:<browseId>")."""
        catalogue = os.environ.get("REQUIEM_HELPER_FAKE_SEARCH")
        if catalogue:
            with open(catalogue) as f:
                return json.load(f).get(key, empty)
        return empty

    @op("artist")
    def artist(job, args):
        return page("artist:" + args["channelId"], {"channelId": args["channelId"], "call": called()})

    @op("artist_songs")
    def artist_songs(job, args):
        return page("songs:" + args["channelId"],
                    [{"videoId": "vid00000001", "channel": args["channelId"], "call": called()}])

    @op("album")
    def album(job, args):
        return page("album:" + args["browseId"], {"browseId": args["browseId"], "call": called()})


def downloads(op, Failure):
    """Stands in for yt-dlp's download: one second of AAC and a JPEG thumbnail made by ffmpeg.
    Ids starting with gone fail for good, flaky fail for now, blip fail for now their first two
    times (counted in the log), block is refused its first time as YouTube does to who asks too
    much, slow take five seconds (checking for cancellation) and big go over the size limit.
    Each call is logged, one id per line."""

    @op("download")
    def download(job, args):
        video, folder = args["videoId"], args["dir"]
        if not os.path.isabs(folder) or not os.path.isdir(folder) or os.listdir(folder):
            raise Failure("invalid", "dir must be an empty folder")
        log = os.environ.get("REQUIEM_HELPER_FAKE_DOWNLOAD_LOG")
        if log:
            with open(log, "a") as f:
                f.write(video + "\n")
        job.progress({"stage": "download"})
        if video.startswith("gone"):
            raise Failure("unavailable", "video unavailable", False)
        if video.startswith("blip") and log:
            with open(log) as f:
                if f.read().split().count(video) <= 2:
                    raise Failure("transient", "provider unreachable", True)
        if video.startswith("block") and log:
            with open(log) as f:
                if f.read().split().count(video) <= 1:
                    raise Failure("limited", "the provider asks for fewer requests", True)
        if video.startswith("flaky"):
            raise Failure("transient", "provider unreachable", True)
        if video.startswith("big"):
            raise Failure("limit", "download size or time limit reached")
        if video.startswith("slow"):
            end = time.monotonic() + 5
            while time.monotonic() < end:
                job.check()
                time.sleep(0.01)
        quiet = ["ffmpeg", "-nostdin", "-v", "error", "-y"]
        subprocess.run(quiet + ["-f", "lavfi", "-i", "sine=frequency=440:duration=1",
                                "-c:a", "aac", "-b:a", "32k", os.path.join(folder, "audio.m4a")], check=True)
        subprocess.run(quiet + ["-f", "lavfi", "-i", "color=c=blue:s=32x32", "-frames:v", "1",
                                os.path.join(folder, "audio.jpg")], check=True)
        job.progress({"stage": "processing"})
        credits = None
        if os.environ.get("REQUIEM_HELPER_FAKE_SEARCH"):
            with open(os.environ["REQUIEM_HELPER_FAKE_SEARCH"]) as f:
                credits = json.load(f).get("credits:" + video)
        return {"file": "audio.m4a", "thumbnail": "audio.jpg", "credits": credits,
                "metadata": {"album": None if video.startswith("single") else "Álbum del proveedor", "artists": ["Ola Lenta", "Faro Sur"],
                             "albumArtist": None, "duration": 1.0}}

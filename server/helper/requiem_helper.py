"""Requiem's Python helper (#81): yt-dlp (and later ytmusicapi), nothing else.

The Rust server starts this process, sends it work, cancels it and stops it. It speaks
protocol 1: one JSON object per line on stdin and stdout.

    -> {"id": 7, "op": "resolve", "args": {...}}   run an operation
    -> {"cancel": 7}                                 stop it at its next check
    -> {"shutdown": true}                            cancel everything and exit
    <- {"hello": {"protocol": 1, "pid": 123}}       once, when ready
    <- {"id": 7, "progress": {...}}                  any number of times
    <- {"id": 7, "result": ...}                      or
    <- {"id": 7, "error": {"kind": ..., "message": ..., "retryable": ..., "said": ...}}

It never receives an account: Rust decides who may ask for what. Its temporary files go to
TMPDIR, a folder Rust gives each instance and removes when the instance ends. Provider
messages can hold signed URLs, cookies or paths, so errors carry a short description instead.
Only a failure nobody has a name for brings some of its own words in `said`, for the log
(`own_words`).
"""

import importlib
import json
import os
import re
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from types import SimpleNamespace

PROTOCOL = 1
VIDEO_ID = re.compile(r"^[A-Za-z0-9_-]{11}$")


class Cancelled(Exception):
    pass


class Failure(Exception):
    def __init__(self, kind, message, retryable=False, said=None):
        super().__init__(message)
        self.kind, self.message, self.retryable, self.said = kind, message, retryable, said

    def answer(self):
        return {"kind": self.kind, "message": self.message, "retryable": self.retryable,
                **({"said": self.said} if self.said else {})}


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


# yt-dlp starts with the site and the video: an id may hold any word or number looked for below.
SUBJECT = re.compile(r"^(?:error:\s*)?(?:\[[^\]]*\]\s*)?(?:[\w-]{11}:\s*)?", re.IGNORECASE)
WORD = re.compile(r"[^\W\d_]{1,20}(?:['’-][^\W\d_]{1,20})?[.,:;!?)]*|\d{1,4}[.,:;%)]*")

# What YouTube and yt-dlp say, by kind, in the order it is looked for. A limit goes first: YouTube calls the song
# unavailable too, and yt-dlp writes both in one message. Then what no other try will change, and last a bad moment.
# The short reasons are 0.X's describe_error.
LIMITED = (("bot check", ("not a bot",)), ("captcha", ("captcha",)),
           ("rate limited", ("rate-limited", "this content isn't available, try again later", "too many requests",
                             "http error 429")))
UNAVAILABLE = (
    ("age-restricted", ("confirm your age", "verify your age", "inappropriate for some", "sure you're an adult")),
    ("private video", ("private video", "video is private")),
    ("no audio format", ("requested format is not available", "no video formats", "no audio", "drm protected")),
    ("requires sign-in", ("members-only", "join this channel", "requires payment", "only available for registered")),
    ("video unavailable", ("video unavailable", "video is unavailable", "is not available", "isn't available",
                           "no longer available", "has been removed", "been terminated", "available in your country", "blocked it")),
    ("requires sign-in", ("sign in",)))
TRANSIENT = (("blocked by the provider", ("http error 403", "forbidden")),
             ("provider unreachable", ("timed out", "timeout", "connection", "temporarily", "503", "500",
                                       "unable to download", "unable to extract", "nsig", "signature", "fragment",
                                       "try again later", "network error", "needs to be reloaded")))


def describe(exc):
    """What a provider's failure is: `limited` (it wants fewer requests), `unavailable` (the song cannot be had),
    `transient` (a bad moment) or `unknown`; the short reason, and whether asking again may help."""
    low = SUBJECT.sub("", str(exc)).lower().replace("’", "'")
    for kind, retryable, reasons in (("limited", True, LIMITED), ("unavailable", False, UNAVAILABLE),
                                     ("transient", True, TRANSIENT)):
        for reason, signs in reasons:
            if any(sign in low for sign in signs):
                return kind, reason, retryable
    return "unknown", "source unavailable or unsupported", False


def own_words(exc):
    """The start of a provider's message, for the log: plain words and short numbers only. Anything else (addresses,
    paths, cookies, signatures, ids) becomes a gap."""
    words = [w if WORD.fullmatch(w.strip("(\"'")) else "…" for w in SUBJECT.sub("", str(exc)).split()]
    return " ".join(w for i, w in enumerate(words) if w != "…" or words[i - 1:i] != ["…"])[:120]


def failure_of(exc):
    kind, reason, retryable = describe(exc)
    return Failure(kind, reason, retryable, own_words(exc) if kind == "unknown" else None)


@op("version")
def version(job, args):
    try:
        from yt_dlp.version import __version__ as ytdlp
    except ImportError:
        ytdlp = None
    return {"protocol": PROTOCOL, "python": sys.version.split()[0], "ytDlp": ytdlp}


class Resolver:
    """One long-lived extractor per worker thread (0.X kept one for all, behind a lock): a fresh
    one per song repeats the provider's start-up work, about 1.7 s against 0.9 s, and one shared
    extractor resolves one song at a time. YoutubeDL is not safe across threads, so each thread
    has its own. Replaced after a failure, after 20 minutes so that refreshed cookies are read,
    and when YouTube refused the audio of a location it gave: it does so to all the locations of a
    session or to none (24-12-2026: 8 of 8 in two sessions, none in the other six)."""

    REUSE_SECONDS = 20 * 60
    OPTS = {"quiet": True, "no_warnings": True, "noconfig": True, "noprogress": True,
            "format": "bestaudio[ext=m4a]/bestaudio", "noplaylist": True, "cachedir": False}

    REMEMBERED = 500

    def __init__(self):
        self.local = threading.local()
        self.lock = threading.Lock()
        self.given = {}  # Which session gave the last location of each video.

    def close(self):
        session, self.local.session = getattr(self.local, "session", None), None
        if session is not None:
            try:
                session.ydl.close()
            except Exception:  # Closing a broken extractor must not hide the first error.
                pass

    def refused(self, video):
        """The session that gave this location is not used again, whatever thread it belongs to."""
        with self.lock:
            session = self.given.pop(video, None)
        if session is None:
            self.close()
        else:
            session.spent = True  # Its own thread closes it.

    def resolve(self, video):
        from yt_dlp import YoutubeDL

        session = getattr(self.local, "session", None)
        if session is None or session.spent or time.monotonic() - session.born > self.REUSE_SECONDS:
            self.close()
            opts = dict(self.OPTS)
            cookies = os.environ.get("REQUIEM_HELPER_COOKIES")
            if cookies and os.path.isfile(cookies):
                # yt-dlp rewrites its cookie file: each extractor gets a private copy in TMPDIR.
                copy = os.path.join(os.environ.get("TMPDIR", "/tmp"), f"cookies-{threading.get_ident()}.txt")
                with open(cookies, "rb") as src, open(copy, "wb") as dst:
                    dst.write(src.read())
                opts["cookiefile"] = copy
            session = SimpleNamespace(ydl=YoutubeDL(opts), born=time.monotonic(), spent=False)
            self.local.session = session
        try:
            info = session.ydl.extract_info(f"https://www.youtube.com/watch?v={video}", download=False)
        except BaseException:
            self.close()  # Never reuse an extractor that just failed.
            raise
        with self.lock:
            self.given.pop(video, None)
            self.given[video] = session
            while len(self.given) > self.REMEMBERED:
                del self.given[next(iter(self.given))]
        return info


_resolver = Resolver()


@op("resolve")
def resolve(job, args):
    video = args.get("videoId")
    if not isinstance(video, str) or not VIDEO_ID.fullmatch(video):
        raise Failure("invalid", "videoId must be 11 characters")
    job.check()
    if args.get("refused"):
        _resolver.refused(video)
    try:
        info = _resolver.resolve(video)
    except Exception as exc:
        raise failure_of(exc) from None
    if not info:
        raise Failure("unknown", "no information", False)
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


# YouTube Music through ytmusicapi (#82). The answers keep 0.X's shapes and normalisation
# (services/ytdlp_service.py); tests/test_helper_parity.py checks them against 0.X itself.

_clients = threading.local()


def _client(job):
    """An anonymous client per worker thread, kept so its HTTPS connection is reused; every
    request first checks that the operation still has a caller."""
    _clients.job = job
    if getattr(_clients, "ytm", None) is None:
        import requests
        from ytmusicapi import YTMusic

        session = requests.Session()
        request = session.request

        def checked(*args, **kwargs):
            _clients.job.check()
            kwargs.setdefault("timeout", 30)
            return request(*args, **kwargs)

        session.request = checked
        _clients.ytm = YTMusic(requests_session=session)
    return _clients.ytm


def _last_thumbnail(item):
    thumbs = item.get("thumbnails") or []
    return thumbs[-1]["url"] if thumbs else None


def _names(item, default="Unknown"):
    return ", ".join(a["name"] for a in item.get("artists") or [] if a.get("name")) or default


def _songs(entries, limit):
    out = []
    for r in entries:
        video_id = r.get("videoId")
        if not video_id:
            continue
        out.append({
            "videoId": video_id,
            "title": r.get("title") or "Unknown",
            "channel": _names(r, "") or r.get("author") or r.get("channel") or "Unknown",
            "duration": r.get("duration_seconds") or 0,
            "thumbnail": _last_thumbnail(r),
            "album": (r.get("album") or {}).get("name") or "",
        })
        if len(out) >= limit:
            break
    return out


def _youtube_search(query, limit):
    from yt_dlp import YoutubeDL

    opts = {"quiet": True, "no_warnings": True, "noconfig": True, "extract_flat": True,
            "skip_download": True, "cachedir": False}
    with YoutubeDL(opts) as ydl:
        result = ydl.extract_info(f"ytsearch{limit}:{query}", download=False)
    out = []
    for e in (result or {}).get("entries") or []:
        if not e:
            continue
        thumbs = e.get("thumbnails")
        thumbnail = thumbs[-1].get("url") if isinstance(thumbs, list) and thumbs else e.get("thumbnail")
        out.append({
            "videoId": e.get("id"),
            "title": e.get("title") or "Unknown",
            "channel": e.get("channel") or e.get("uploader") or "Unknown",
            "duration": e.get("duration") or 0,
            "thumbnail": thumbnail,
        })
    return out[:limit]


def _provider(call):
    """Runs a provider call; its exception becomes a short, retryable-or-not failure."""
    try:
        return call()
    except (Cancelled, Failure):
        raise
    except Exception as exc:
        raise failure_of(exc) from None


@op("search")
def search(job, args):
    query, limit, source = args["query"], args["limit"], args["source"]
    if source != "youtube_music":
        return _provider(lambda: _youtube_search(query, limit))
    ytm = _client(job)
    out = _songs(_provider(lambda: ytm.search(query, filter="songs", limit=limit)), limit)
    if not out:
        # Some content is filed as "videos" on YouTube Music rather than "songs".
        job.check()
        out = _songs(_provider(lambda: ytm.search(query, filter="videos", limit=limit)), limit)
    return out


def _artists(entries, limit):
    out = []
    for r in entries:
        result_type = r.get("resultType") or ""
        if result_type and result_type != "artist":
            continue
        channel_id = r.get("browseId") or ""
        if not channel_id:
            continue
        out.append({
            "channelId": channel_id,
            "name": r.get("artist") or r.get("name") or "Unknown",
            "thumbnail": _last_thumbnail(r),
            "subscribers": r.get("subscribers") or "",
        })
        if len(out) >= limit:
            break
    return out


@op("search_artists")
def search_artists(job, args):
    query, limit = args["query"], args["limit"]
    ytm = _client(job)
    out = _artists(_provider(lambda: ytm.search(query, filter="artists", limit=limit)), limit)
    if not out:
        job.check()
        out = _artists(_provider(lambda: ytm.search(query, limit=limit)), limit)
    return out


def _track(s):
    return {
        "videoId": s.get("videoId"),
        "title": s.get("title") or "Unknown",
        "artist": _names(s),
        "album": (s.get("album") or {}).get("name") or "",
        "duration": s.get("duration_seconds") or 0,
        "thumbnail": _last_thumbnail(s),
    }


def _release(r):
    return {
        "browseId": r.get("browseId"),
        "title": r.get("title") or "Unknown",
        "year": r.get("year") or "",
        "type": r.get("type") or "Album",
        "thumbnail": _last_thumbnail(r),
    }


@op("artist")
def artist(job, args):
    channel_id = args["channelId"]
    ytm = _client(job)
    data = _provider(lambda: ytm.get_artist(channel_id))

    def releases(section):
        # get_artist gives a preview; the full list needs get_artist_albums with its params.
        params = section.get("params")
        if params:
            job.check()
            try:
                return ytm.get_artist_albums(channel_id, params, limit=100) or []
            except Exception:  # 0.X falls back to the preview on any failure.
                pass
        return section.get("results") or []

    return {
        "channelId": channel_id,
        "name": data.get("name") or "Unknown",
        "description": data.get("description") or "",
        "thumbnail": _last_thumbnail(data),
        "topSongs": [_track(s) for s in (data.get("songs") or {}).get("results") or [] if s.get("videoId")],
        "albums": [_release(r) for r in releases(data.get("albums") or {}) if r.get("browseId")],
        "singles": [_release(r) for r in releases(data.get("singles") or {}) if r.get("browseId")],
    }


@op("artist_songs")
def artist_songs(job, args):
    channel_id = args["channelId"]
    ytm = _client(job)
    songs = (_provider(lambda: ytm.get_artist(channel_id)).get("songs") or {})
    browse_id = songs.get("browseId")
    if browse_id:
        job.check()
        results = _provider(lambda: ytm.get_playlist(browse_id, limit=200)).get("tracks") or []
    else:
        results = songs.get("results") or []
    return [{**_track(s), "videoId": s["videoId"]} for s in results if s.get("videoId")]


# Who is who on YouTube Music (#51). These answer for several at once, so that a library's artists need the helper
# for a short while only. What YouTube did not answer comes as None, which is never the same as "there is none".

_background = ThreadPoolExecutor(max_workers=1)


def _people(item):
    """Each credited name with its channel; None when YouTube Music has no page for that name."""
    return [{"name": a["name"], "channelId": a.get("id") if isinstance(a.get("id"), str) else None}
            for a in item.get("artists") or [] if isinstance(a, dict) and isinstance(a.get("name"), str) and a["name"]]


def _each(job, items, ask):
    """`ask` for each item, by item. After two failures in a row it asks no more."""
    out, failed = {}, 0
    for item in items:
        job.check()
        out[item] = None
        if failed < 2:
            try:
                out[item], failed = ask(item), 0
            except (Cancelled, Failure):
                raise
            except Exception:
                failed += 1
    return out


def _credits(job, video):
    """Who a video credits. Empty when the video is gone or not on YouTube Music."""
    try:
        rows = _client(job).get_watch_playlist(videoId=video, limit=1).get("tracks") or []
    except Exception as exc:
        if str(exc).startswith("No content returned by the server"):
            return []
        raise
    return next((_people(row) for row in rows if isinstance(row, dict) and row.get("videoId") == video), [])


def _credits_or_none(job, video):
    try:
        return _credits(job, video)
    except Exception:
        return None


@op("credits")
def credits(job, args):
    return _each(job, args["videoIds"], lambda video: _credits(job, video))


@op("song_credits")
def song_credits(job, args):
    """The first songs found for each query, with who they credit."""
    ytm = _client(job)
    return _each(job, args["queries"], lambda query: [
        {"title": s.get("title") or "", "artists": _people(s)} for s in ytm.search(query, filter="songs", limit=5)[:5]])


@op("artists_named")
def artists_named(job, args):
    ytm = _client(job)
    return _each(job, args["names"], lambda name: [
        {"channelId": a["channelId"], "name": a["name"]} for a in _artists(ytm.search(name, filter="artists", limit=5), 5)])


@op("artist_pages")
def artist_pages(job, args):
    """What a channel is: an artist's page with its name and photo, or the channel of somebody else (a person, a
    label, "Various Artists" on a compilation). With `titles`, also the titles of the artist's songs."""
    ytm = _client(job)

    def page(channel):
        # ytmusicapi reads artists' pages only, and fails alike with any other: the header tells them apart.
        header = ytm._send_request("browse", {"browseId": channel}).get("header") or {}
        artist = header.get("musicImmersiveHeaderRenderer")
        if artist is None:
            if "musicVisualHeaderRenderer" in header:
                return {"artist": False}
            raise KeyError("header")
        photo = (artist.get("thumbnail") or {}).get("musicThumbnailRenderer") or {}
        out = {"artist": True, "name": artist["title"]["runs"][0]["text"], "image": _last_thumbnail(photo.get("thumbnail") or {})}
        if args.get("titles"):
            job.check()
            songs = ytm.get_artist(channel).get("songs") or {}
            rows = songs.get("results") or []
            if songs.get("browseId"):
                job.check()
                rows = ytm.get_playlist(songs["browseId"], limit=200).get("tracks") or []
            out["titles"] = [s["title"] for s in rows if s.get("title")]
        return out

    return _each(job, args["channelIds"], page)


@op("radio")
def radio(job, args):
    """A recording's radio (0.X `continuation.radio`): the songs YouTube Music plays after it, as
    the provider lists them. The server keeps the ones it may stream."""
    video_id = args["videoId"]
    ytm = _client(job)
    response = _provider(lambda: ytm.get_watch_playlist(videoId=video_id, radio=True, limit=12))
    rows = response.get("tracks") if isinstance(response, dict) else None
    out = []
    for row in rows if isinstance(rows, list) else []:
        if not isinstance(row, dict) or not isinstance(row.get("videoId"), str):
            continue
        album = row.get("album")
        out.append({
            "videoId": row["videoId"],
            "title": row.get("title") if isinstance(row.get("title"), str) else None,
            "artist": ", ".join(a["name"] for a in row.get("artists") or []
                                if isinstance(a, dict) and isinstance(a.get("name"), str)),
            "album": album.get("name") if isinstance(album, dict) and isinstance(album.get("name"), str) else None,
        })
    return out


@op("album")
def album(job, args):
    browse_id = args["browseId"]
    data = _provider(lambda: _client(job).get_album(browse_id))
    artist = _names(data)
    tracks = [{
        "videoId": t["videoId"],
        "title": t.get("title") or "Unknown",
        "artist": _names(t, artist),
        "trackNumber": t.get("trackNumber") or 0,
        "duration": t.get("duration_seconds") or 0,
    } for t in data.get("tracks") or [] if t.get("videoId")]
    return {
        "browseId": browse_id,
        "title": data.get("title") or "Unknown",
        "artist": artist,
        "year": data.get("year") or "",
        "type": data.get("type") or "Album",
        "thumbnail": _last_thumbnail(data),
        "tracks": tracks,
    }


# Downloads (#85): yt-dlp only. Rust gives the folder, checks permissions before asking, tags
# the file and publishes it; nothing here touches a library.

DOWNLOAD_SECONDS = 180
# YouTube refuses some media URLs it has just handed out (HTTP 403 on the audio, after the page was
# read). Measured in the lab (#85): extracting again at once gives a working URL in 10 of 11 cases,
# the remaining one at the second try. Waiting first does not help.
REFUSED_URL_RETRIES = 2


def _cookie_copy(opts):
    cookies = os.environ.get("REQUIEM_HELPER_COOKIES")
    if cookies and os.path.isfile(cookies):
        copy = os.path.join(os.environ.get("TMPDIR", "/tmp"), f"cookies-dl-{threading.get_ident()}.txt")
        with open(cookies, "rb") as src, open(copy, "wb") as dst:
            dst.write(src.read())
        opts["cookiefile"] = copy


def _download_folder(args):
    folder = args.get("dir")
    if not isinstance(folder, str) or not os.path.isabs(folder) or os.path.islink(folder) \
            or not os.path.isdir(folder) or os.listdir(folder):
        raise Failure("invalid", "dir must be an empty folder")
    return folder


@op("download")
def download(job, args):
    """The best audio of a video into `dir` as 0.X fetched it (m4a when offered, otherwise the
    source codec remuxed by ffmpeg, never re-encoded), plus its thumbnail. At most `maxBytes`
    and 180 s. Returns the file names, what the provider said about the recording, and who it
    credits with their channels (None when it did not say)."""
    from yt_dlp import YoutubeDL

    video = args.get("videoId")
    if not isinstance(video, str) or not VIDEO_ID.fullmatch(video):
        raise Failure("invalid", "videoId must be 11 characters")
    folder = _download_folder(args)
    maximum = args.get("maxBytes")
    if type(maximum) is not int or maximum <= 0:
        raise Failure("invalid", "maxBytes must be a positive integer")
    host = "music.youtube.com" if args.get("source") == "youtube_music" else "www.youtube.com"
    started = time.monotonic()
    seen = {"stage": None}

    def stage(name):
        if seen["stage"] != name:
            seen["stage"] = name
            job.progress({"stage": name})

    def hook(d):
        job.check()
        stage("download" if d.get("status") != "finished" else "processing")
        if (d.get("downloaded_bytes") or 0) > maximum or time.monotonic() - started > DOWNLOAD_SECONDS:
            raise Failure("limit", "download size or time limit reached")

    def processing(d):
        job.check()
        stage("processing")

    opts = {
        "quiet": True, "no_warnings": True, "noconfig": True, "noprogress": True, "cachedir": False,
        "format": "bestaudio[ext=m4a]/bestaudio",
        "outtmpl": os.path.join(folder, "audio.%(ext)s"),
        "noplaylist": True,
        "max_filesize": maximum,
        "concurrent_fragment_downloads": 1,
        "postprocessors": [{"key": "FFmpegExtractAudio", "preferredcodec": "best"}],
        "writethumbnail": True,
        "progress_hooks": [hook],
        "postprocessor_hooks": [processing],
        "socket_timeout": 30,
        "retries": 2,
        "fragment_retries": 2,
    }
    _cookie_copy(opts)
    # Asked while the audio comes, so that it takes no time of its own.
    credited = _background.submit(_credits_or_none, job, video)
    for attempt in range(1 + REFUSED_URL_RETRIES):
        job.check()
        try:
            with YoutubeDL(opts) as ydl:
                info = ydl.extract_info(f"https://{host}/watch?v={video}", download=True)
            break
        except (Cancelled, Failure):
            raise
        except Exception as exc:
            # A hook's exception arrives wrapped by yt-dlp.
            cause, seen_causes = exc, 0
            while cause is not None and not isinstance(cause, (Cancelled, Failure)) and seen_causes < 10:
                wrapped = getattr(cause, "exc_info", None)
                cause = (wrapped[1] if wrapped and len(wrapped) > 1 else None) or cause.__cause__ or cause.__context__
                seen_causes += 1
            if not isinstance(cause, (Cancelled, Failure)):
                cause = None
            if cause is not None:
                raise cause from None
            failure = failure_of(exc)
            if failure.message == "blocked by the provider" and attempt < REFUSED_URL_RETRIES:
                # The folder was empty when given: whatever is in it now is this attempt's.
                for name in os.listdir(folder):
                    os.remove(os.path.join(folder, name))
                continue
            raise failure from None
    if not info:
        raise Failure("unknown", "no information", False)
    names = sorted(os.listdir(folder))
    audio = [n for n in names if n.startswith("audio.") and n.rsplit(".", 1)[-1] in AUDIO_SUFFIXES]
    if len(audio) != 1:
        raise Failure("unavailable", "no audio format", False)
    thumbnails = [n for n in names if n.startswith("audio.") and n.rsplit(".", 1)[-1] in IMAGE_SUFFIXES]
    same = info.get("id") == video
    artists = info.get("artists") if same and isinstance(info.get("artists"), list) else []
    return {
        "file": audio[0],
        "thumbnail": thumbnails[0] if thumbnails else None,
        "metadata": {
            "album": info.get("album") if same and isinstance(info.get("album"), str) else None,
            "artists": [a for a in artists if isinstance(a, str)],
            "albumArtist": info.get("album_artist") if same and isinstance(info.get("album_artist"), str) else None,
            "duration": info.get("duration") if isinstance(info.get("duration"), (int, float)) else None,
        },
        "credits": _within(credited, 5),
    }


def _within(future, seconds):
    try:
        return future.result(timeout=seconds)
    except Exception:
        return None


AUDIO_SUFFIXES = {"m4a", "mp3", "opus", "ogg", "webm", "flac", "aac", "wav"}
IMAGE_SUFFIXES = {"jpg", "jpeg", "png", "webp"}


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
            send({"id": job.id, "error": f.answer()})
        except Exception as exc:  # One failed operation must never end the helper.
            send({"id": job.id, "error": failure_of(exc).answer()})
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

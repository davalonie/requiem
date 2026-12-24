"""The helper's download operation (#85) with a fake yt-dlp: what it returns, and how a limit, a
cancellation and a provider refusal reach Rust. Run with the backend's environment:
`.venv/bin/python -m pytest server/helper/test_helper_download.py`.
"""

import sys
import threading
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import requiem_helper as helper  # noqa: E402


class FakeDownloadError(Exception):
    """yt-dlp's DownloadError: the hook's exception arrives as exc_info."""

    def __init__(self, message, exc_info=None):
        super().__init__(message)
        self.exc_info = exc_info


class FakeYoutubeDL:
    """Calls the progress hooks with `progress` and then does `then`."""

    progress = [{"status": "downloading", "downloaded_bytes": 10}, {"status": "finished"}]
    then = "write"
    # How many of the next attempts get a refused media URL, leaving a partial file behind.
    forbidden = 0
    attempts = 0

    def __init__(self, opts):
        self.opts = opts

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False

    def extract_info(self, url, download):
        assert download and url.startswith("https://music.youtube.com/watch?v=")
        folder = Path(self.opts["outtmpl"]).parent
        assert not any(folder.iterdir()), "each attempt starts in an empty folder"
        type(self).attempts += 1
        if type(self).forbidden > 0:
            type(self).forbidden -= 1
            (folder / "audio.m4a.part").write_bytes(b"part")
            raise FakeDownloadError("ERROR: unable to download video data: HTTP Error 403: Forbidden")
        for update in self.progress:
            try:
                for hook in self.opts["progress_hooks"]:
                    hook(update)
            except Exception as exc:
                raise FakeDownloadError("ERROR: wrapped", (type(exc), exc, None)) from None
        if self.then == "unavailable":
            raise FakeDownloadError("ERROR: [youtube] abc: Video unavailable")
        (folder / "audio.m4a").write_bytes(b"audio")
        (folder / "audio.webp").write_bytes(b"image")
        return {"id": "abcdefghijk", "album": "Costa", "artists": ["Ola Lenta", 3, "Mar"], "duration": 201}


class Job:
    def __init__(self):
        self.cancelled = threading.Event()
        self.updates = []

    def progress(self, value):
        self.updates.append(value)

    def check(self):
        if self.cancelled.is_set():
            raise helper.Cancelled()


@pytest.fixture(autouse=True)
def fake_ytdlp(monkeypatch):
    import types

    module = types.ModuleType("yt_dlp")
    module.YoutubeDL = FakeYoutubeDL
    monkeypatch.setitem(sys.modules, "yt_dlp", module)
    monkeypatch.setattr(FakeYoutubeDL, "progress", list(FakeYoutubeDL.progress))
    monkeypatch.setattr(FakeYoutubeDL, "then", "write")
    monkeypatch.setattr(FakeYoutubeDL, "forbidden", 0)
    monkeypatch.setattr(FakeYoutubeDL, "attempts", 0)


@pytest.fixture(autouse=True)
def credited(monkeypatch):
    """Who YouTube Music credits, by video; a missing one is a failure."""
    known = {"abcdefghijk": [{"name": "Ola Lenta", "channelId": "UC1"}, {"name": "Mar", "channelId": None}]}
    monkeypatch.setattr(helper, "_credits", lambda job, video: known[video])
    return known


def args(tmp_path, **extra):
    return {"videoId": "abcdefghijk", "source": "youtube_music", "dir": str(tmp_path), "maxBytes": 1000, **extra}


def test_returns_the_files_and_what_the_provider_said(tmp_path):
    job = Job()
    result = helper.download(job, args(tmp_path))
    assert result == {"file": "audio.m4a", "thumbnail": "audio.webp",
                      "metadata": {"album": "Costa", "artists": ["Ola Lenta", "Mar"], "albumArtist": None,
                                   "duration": 201},
                      "credits": [{"name": "Ola Lenta", "channelId": "UC1"}, {"name": "Mar", "channelId": None}]}
    assert job.updates == [{"stage": "download"}, {"stage": "processing"}]


def test_a_song_without_its_credits_is_still_a_song(tmp_path, credited):
    credited.clear()
    assert helper.download(Job(), args(tmp_path))["credits"] is None


def test_the_size_limit_survives_yt_dlp_wrapping_it(tmp_path):
    FakeYoutubeDL.progress = [{"status": "downloading", "downloaded_bytes": 5000}]
    with pytest.raises(helper.Failure) as caught:
        helper.download(Job(), args(tmp_path))
    assert (caught.value.kind, caught.value.message) == ("limit", "download size or time limit reached")


def test_a_cancelled_job_stops_before_fetching(tmp_path):
    job = Job()
    job.cancelled.set()
    with pytest.raises(helper.Cancelled):
        helper.download(job, args(tmp_path))


def test_a_provider_refusal_gives_its_short_reason(tmp_path):
    FakeYoutubeDL.then = "unavailable"
    with pytest.raises(helper.Failure) as caught:
        helper.download(Job(), args(tmp_path))
    assert (caught.value.kind, caught.value.message, caught.value.retryable) == (
        "unavailable", "video unavailable", False)


def test_a_refused_media_url_is_fetched_again_at_once(tmp_path):
    FakeYoutubeDL.forbidden = 2
    result = helper.download(Job(), args(tmp_path))
    assert result["file"] == "audio.m4a" and FakeYoutubeDL.attempts == 3
    assert sorted(p.name for p in tmp_path.iterdir()) == ["audio.m4a", "audio.webp"]


def test_a_url_refused_three_times_is_a_transient_failure(tmp_path):
    FakeYoutubeDL.forbidden = 3
    with pytest.raises(helper.Failure) as caught:
        helper.download(Job(), args(tmp_path))
    assert (caught.value.kind, caught.value.message, caught.value.retryable) == (
        "transient", "blocked by the provider", True)
    assert FakeYoutubeDL.attempts == 3


@pytest.mark.parametrize("bad", [
    {"videoId": "short"},
    {"maxBytes": 0},
    {"maxBytes": True},
    {"dir": "relative/folder"},
])
def test_refuses_bad_arguments(tmp_path, bad):
    with pytest.raises(helper.Failure) as caught:
        helper.download(Job(), args(tmp_path, **bad))
    assert caught.value.kind == "invalid"


def test_refuses_a_folder_that_is_not_empty(tmp_path):
    (tmp_path / "left.m4a").write_bytes(b"x")
    with pytest.raises(helper.Failure):
        helper.download(Job(), args(tmp_path))

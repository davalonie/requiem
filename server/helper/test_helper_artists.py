"""Who is who on YouTube Music (#51): the operations that answer for several artists at once, with a fake ytmusicapi
client. What did not answer is None, never "there is none". Run with the backend's environment:
`.venv/bin/python -m pytest server/helper/test_helper_artists.py`.
"""

import sys
import threading
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import requiem_helper as helper  # noqa: E402

THREE = [{"name": "Ola Lenta", "id": "UC1"}, {"name": "Mar", "id": "UC2"}, {"name": "Sin Ficha", "id": None}, {"id": "UC3"}]


def header(name, *urls):
    thumbnails = [{"url": url} for url in urls]
    return {"header": {"musicImmersiveHeaderRenderer": {
        "title": {"runs": [{"text": name}]}, "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": thumbnails}}}}}}


class FakeYTMusic:
    asked = []

    def __init__(self, *args, **kwargs):
        pass

    def get_watch_playlist(self, videoId=None, limit=None):
        FakeYTMusic.asked.append(videoId)
        if videoId.startswith("gone"):
            raise RuntimeError("No content returned by the server.\nEnsure you have access to it.")
        if videoId.startswith("down"):
            raise RuntimeError("Server returned HTTP 503: Service Unavailable.")
        if videoId == "other":
            return {"tracks": [{"videoId": "another", "artists": THREE}]}
        return {"tracks": ["not a row", {"videoId": videoId, "artists": THREE}]}

    def search(self, query, filter=None, limit=None):
        FakeYTMusic.asked.append(query)
        if filter == "artists":
            return [{"browseId": "UC1", "artist": "Mar"}, {"browseId": "", "artist": "Mar"}, {"browseId": "UC9", "artist": "Marea"}]
        return [{"title": "Costa", "artists": THREE[:1]}, {"artists": None}] * 4

    def _send_request(self, endpoint, body):
        assert endpoint == "browse"
        channel = body["browseId"]
        FakeYTMusic.asked.append(channel)
        return {"UCartist": header("Ola Lenta", "small", "large"), "UCplain": header("Mar"),
                "UClabel": {"header": {"musicVisualHeaderRenderer": {"title": {}}}},
                "UCstrange": {"header": {"somethingNew": {}}}, "UCempty": {}}[channel]

    def get_artist(self, channel):
        songs = {"results": [{"title": "Uno"}, {"title": None}]}
        return {"songs": {**songs, "browseId": "VL1"} if channel == "UCartist" else songs}

    def get_playlist(self, browse, limit=None):
        assert (browse, limit) == ("VL1", 200)
        return {"tracks": [{"title": "Uno"}, {"title": "Dos"}, {}]}


@pytest.fixture(autouse=True)
def fake(monkeypatch):
    import types

    module = types.ModuleType("ytmusicapi")
    module.YTMusic = FakeYTMusic
    monkeypatch.setitem(sys.modules, "ytmusicapi", module)
    monkeypatch.setattr(helper, "_clients", threading.local())
    FakeYTMusic.asked = []


def run(name, **args):
    return helper.OPS[name](helper.Job(1, lambda _: None), args)


def test_each_performer_comes_with_their_own_channel():
    named = [{"name": "Ola Lenta", "channelId": "UC1"}, {"name": "Mar", "channelId": "UC2"}, {"name": "Sin Ficha", "channelId": None}]
    assert run("credits", videoIds=["one", "gone1", "down1", "other"]) == {"one": named, "gone1": [], "down1": None, "other": []}


def test_after_two_failures_in_a_row_it_asks_no_more():
    assert run("credits", videoIds=["down1", "one", "down2", "down3", "two"]) == {
        "down1": None, "one": run("credits", videoIds=["one"])["one"], "down2": None, "down3": None, "two": None}
    assert FakeYTMusic.asked == ["down1", "one", "down2", "down3", "one"]


def test_a_page_is_an_artist_only_when_youtube_says_so():
    assert run("artist_pages", channelIds=["UCartist", "UCplain", "UClabel", "UCstrange"]) == {
        "UCartist": {"artist": True, "name": "Ola Lenta", "image": "large"},
        "UCplain": {"artist": True, "name": "Mar", "image": None},
        "UClabel": {"artist": False}, "UCstrange": None}
    assert run("artist_pages", channelIds=["UCempty"]) == {"UCempty": None}


def test_the_titles_of_an_artist():
    pages = run("artist_pages", channelIds=["UCartist", "UCplain", "UClabel"], titles=True)
    assert [pages[c].get("titles") for c in pages] == [["Uno", "Dos"], ["Uno"], None]


def test_searches_give_names_with_their_channels():
    assert run("artists_named", names=["Mar"]) == {"Mar": [{"channelId": "UC1", "name": "Mar"}, {"channelId": "UC9", "name": "Marea"}]}
    found = run("song_credits", queries=["Ola Lenta Costa"])["Ola Lenta Costa"]
    assert len(found) == 5 and found[0] == {"title": "Costa", "artists": [{"name": "Ola Lenta", "channelId": "UC1"}]}
    assert found[1] == {"title": "", "artists": []}


def test_a_cancelled_job_asks_nothing():
    job = helper.Job(1, lambda _: None)
    job.cancelled.set()
    with pytest.raises(helper.Cancelled):
        helper.OPS["credits"](job, {"videoIds": ["one"]})
    assert FakeYTMusic.asked == []

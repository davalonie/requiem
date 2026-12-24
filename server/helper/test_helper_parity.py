"""The helper's YouTube Music answers equal 0.X's for the same provider data (#82).

Both read one fake ytmusicapi client: 0.X through services/ytdlp_service.py, the helper through
its operations. Run with the backend's environment:
`.venv/bin/python -m pytest server/helper/test_helper_parity.py`.
"""

import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "middleware"))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import requiem_helper as helper  # noqa: E402

THUMBS = [{"url": "https://img.invalid/small"}, {"url": "https://img.invalid/large"}]


def song(n, **extra):
    return {"videoId": f"vid{n:08d}", "title": f"Canción {n}", "artists": [{"name": "Ola Lenta"}, {"name": "Mar"}],
            "album": {"name": "Costa"}, "duration_seconds": 200 + n, "thumbnails": THUMBS, **extra}


class FakeYTMusic:
    calls = []

    def __init__(self, *args, **kwargs):
        pass

    def search(self, query, filter=None, limit=20):
        FakeYTMusic.calls.append(("search", query, filter))
        if query == "solo videos":
            if filter == "songs":
                return []
            return [{"videoId": "videoonly01", "title": "Directo", "author": "Canal", "duration_seconds": 300}]
        if filter == "songs":
            return [{"title": "sin id"}, song(1), song(2, artists=[], author="Autor"), song(3, album=None, thumbnails=[]),
                    song(4)][: limit + 1]
        if filter == "artists":
            if query == "nadie":
                return []
            return [{"browseId": "UC1", "artist": "Ola Lenta", "thumbnails": THUMBS, "subscribers": "1,2 k"},
                    {"browseId": "", "artist": "Sin canal"}, {"browseId": "UC2", "name": "Mar"}]
        return [{"resultType": "song", "browseId": "x"}, {"resultType": "artist", "browseId": "UC9", "artist": "Nadie"}]

    def get_artist(self, channel_id):
        if channel_id == "UCbroken":
            raise RuntimeError("HTTP Error 503: temporarily unavailable")
        songs = {"results": [song(1), {"title": "sin id"}]}
        if channel_id == "UCplaylist":
            songs["browseId"] = "VLsongs"
        return {"name": "Ola Lenta", "description": "Banda", "thumbnails": THUMBS, "songs": songs,
                "albums": {"params": "p-albums", "results": [{"browseId": "MPREpreview", "title": "Vista"}]},
                "singles": {"params": "p-broken", "results": [{"browseId": "MPREsingle", "title": "Single",
                                                                "year": "2024", "type": "Single"}]}}

    def get_artist_albums(self, channel_id, params, limit=None):
        if params == "p-broken":
            raise RuntimeError("boom")
        return [{"browseId": "MPREa", "title": "Costa", "year": "2023", "thumbnails": THUMBS}, {"title": "sin id"}]

    def get_playlist(self, browse_id, limit=None):
        return {"tracks": [song(7), song(8, album=None), {"title": "sin id"}]}

    def get_watch_playlist(self, videoId=None, radio=False, limit=None):
        FakeYTMusic.calls.append(("watch", videoId, radio, limit))
        if videoId == "UCbroken000":
            raise RuntimeError("HTTP Error 503: temporarily unavailable")
        return {"tracks": [song(1), {"videoId": 7, "title": "id raro"}, "no es un dict",
                           {"videoId": "vid00000009", "title": "Sin album", "artists": [{"name": "Mar"}, {"x": 1}],
                            "album": "plano"}]}

    def get_album(self, browse_id):
        return {"title": "Costa", "artists": [{"name": "Ola Lenta"}], "year": "2023", "type": "EP",
                "thumbnails": THUMBS,
                "tracks": [{"videoId": "t1", "title": "Uno", "trackNumber": 1, "duration_seconds": 180},
                           {"videoId": "t2", "title": "Dos", "artists": [{"name": "Mar"}]}, {"title": "sin id"}]}


@pytest.fixture(autouse=True)
def fake(monkeypatch):
    import ytmusicapi

    monkeypatch.setattr(ytmusicapi, "YTMusic", FakeYTMusic)
    FakeYTMusic.calls = []


def run(name, args):
    return helper.OPS[name](helper.Job(1, lambda _: None), args)


@pytest.mark.parametrize(("query", "limit"), [("ola", 10), ("ola", 2), ("solo videos", 5)])
def test_song_search(query, limit):
    from services import ytdlp_service

    assert run("search", {"query": query, "limit": limit, "source": "youtube_music"}) == \
        ytdlp_service.search(query, limit, "youtube_music")


@pytest.mark.parametrize(("query", "limit"), [("ola", 3), ("ola", 1), ("nadie", 3)])
def test_artist_search(query, limit):
    from services import ytdlp_service

    assert run("search_artists", {"query": query, "limit": limit}) == ytdlp_service.search_artists(query, limit)


@pytest.mark.parametrize("channel", ["UCplain", "UCplaylist"])
def test_artist_and_songs(channel):
    from services import ytdlp_service

    assert run("artist", {"channelId": channel}) == ytdlp_service.get_artist(channel)
    assert run("artist_songs", {"channelId": channel}) == ytdlp_service.get_artist_songs(channel)


def test_album():
    from services import ytdlp_service

    assert run("album", {"browseId": "MPREa"}) == ytdlp_service.get_album("MPREa")


def test_provider_failures_are_short_and_typed():
    with pytest.raises(helper.Failure) as failure:
        run("artist", {"channelId": "UCbroken"})
    assert (failure.value.kind, failure.value.message, failure.value.retryable) == \
        ("transient", "provider unreachable", True)


def test_radio_lists_the_provider_rows_the_server_may_keep():
    assert run("radio", {"videoId": "vid00000001"}) == [
        {"videoId": "vid00000001", "title": "Canción 1", "artist": "Ola Lenta, Mar", "album": "Costa"},
        {"videoId": "vid00000009", "title": "Sin album", "artist": "Mar", "album": None},
    ]
    # 0.X asked for the same radio: twelve songs after this recording.
    assert FakeYTMusic.calls == [("watch", "vid00000001", True, 12)]
    with pytest.raises(helper.Failure):
        run("radio", {"videoId": "UCbroken000"})

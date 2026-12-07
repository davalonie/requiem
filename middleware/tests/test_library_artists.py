import asyncio

import pytest
from fastapi import HTTPException

from services import library_artists as artists


def test_legacy_credits_deduplicate_and_explicit_album_owner_wins():
    names = ["Nikone", "Hard GZ", "Lupita's Friends"]
    combined = ", ".join(names)
    listed = [{"id": n, "name": n} for n in [*names[:2], combined]]
    songs = [{"id": str(i), "artist": combined, "albumArtist": combined} for i in range(3)]
    songs.append({"id": "guest", "artist": combined, "albumArtist": "Nikone"})
    entries = {a["name"]: [s["id"] for s in rows] for a, rows in artists.artist_index(listed, songs).values()}
    assert entries == {n: ["0", "1", "2"] + (["guest"] if n == "Nikone" else []) for n in names}


def test_structured_credits_preserve_artist_names_with_punctuation():
    a = "Tyler, The Creator"
    credits = [{"name": a}, {"name": "Bea"}]
    joined = a + ", Bea"
    songs = [{"id": "1", "artist": joined, "artists": credits, "albumArtists": [{"name": joined}]},
             {"id": "2", "artist": a}]
    entries = {entry["name"]: [s["id"] for s in rows] for entry, rows in artists.artist_index([], songs).values()}
    assert entries == {a: ["1", "2"], "Bea": ["1"]}


def _pages(listed, songs):
    return {entry["name"]: sorted(s["id"] for s in rows) for entry, rows in artists.artist_index(listed, songs).values()}


def _legacy(ident, artist, album_artist=None):
    """How Navidrome returns old text tags: the whole text as one credit, with its own id."""
    album_artist = album_artist or artist
    return {"id": ident, "artist": artist, "artists": [{"id": "nd-" + artist, "name": artist}],
            "albumArtists": [{"id": "nd-" + album_artist, "name": album_artist}]}


def test_shared_credit_goes_to_each_performer_with_any_case_or_spacing():
    eazy, tote = {"id": "e", "name": "EAZYBOI"}, {"id": "t", "name": "ToteKing"}
    for listed_names, artist, album_artist in (
            ([eazy, tote], "EAZYBOI, ToteKing", None),
            ([eazy, tote], "EAZYBOI, ToteKing", "EAZYBOI, Toteking"),   # the case of the report
            ([eazy, tote], "EAZYBOI ,  ToteKing", "eazyboi, toteking")):
        joint = [{"id": "nd-" + artist, "name": artist}, {"id": "nd-" + album_artist, "name": album_artist}] if album_artist else []
        songs = [_legacy("collab", artist, album_artist), {"id": "solo", "artist": "EAZYBOI"}]
        assert _pages([*listed_names, *joint], songs) == {"EAZYBOI": ["collab", "solo"], "ToteKing": ["collab"]}


def test_shared_credit_with_only_one_known_performer_still_reaches_both():
    # Only EAZYBOI has a page: another artist of this library within the credit shows the comma separates names.
    songs = [_legacy("collab", "EAZYBOI, ToteKing"), {"id": "solo", "artist": "EAZYBOI"}]
    pages = _pages([{"id": "e", "name": "EAZYBOI"}, {"id": "nd-EAZYBOI, ToteKing", "name": "EAZYBOI, ToteKing"}], songs)
    assert pages == {"EAZYBOI": ["collab", "solo"], "ToteKing": ["collab"]}


def test_three_performers_with_identified_credits_and_several_songs_of_one():
    credits = [{"id": "a", "name": "Ana"}, {"id": "b", "name": "Bea"}, {"id": "c", "name": "Cris"}]
    songs = [{"id": "trio", "artist": "Ana, Bea, Cris", "artists": credits, "albumArtists": [{"id": "abc", "name": "Ana, Bea, Cris"}]},
             {"id": "a1", "artist": "Ana", "artists": credits[:1], "albumArtists": credits[:1]},
             {"id": "a2", "artist": "Ana", "artists": credits[:1], "albumArtists": credits[:1]}]
    assert _pages([{"id": "a", "name": "Ana"}], songs) == {"Ana": ["a1", "a2", "trio"], "Bea": ["trio"], "Cris": ["trio"]}


def test_a_comma_name_without_corroboration_and_an_explicit_main_artist_are_kept():
    songs = [{"id": "1", "artist": "Tyler, The Creator"},
             {"id": "2", "artist": "Earth, Wind & Fire"},
             {"id": "3", "artist": "Nikone, Hard GZ", "albumArtist": "Nikone"}]
    assert _pages([{"id": "n", "name": "Nikone"}, {"id": "h", "name": "Hard GZ"}], songs) == {
        "Tyler, The Creator": ["1"], "Earth, Wind & Fire": ["2"], "Nikone": ["3"], "Hard GZ": []}


def test_collaborator_credit_keeps_its_artist_id_and_portrait():
    listed = [{"id": "ar-host", "name": "Lúa Norte", "coverArt": "ar-host_1"}]
    songs = [{"id": "s1", "artist": "Lúa Norte, Coral Este",
              "artists": [{"id": "ar-host", "name": "Lúa Norte"}, {"id": "ar-guest", "name": "Coral Este"}]},
             # Only the credit text, elsewhere: the one artist with that name.
             {"id": "s2", "artist": "Coral Este"},
             {"id": "s3", "artist": "Sin Foto", "artists": [{"id": "ar-plain", "name": "Sin Foto"}]}]
    data = artists.artist_index(listed, songs, {"ar-guest": "ar-guest_9", "ar-host": "ar-host_1"})
    guest, guest_songs = data["ar-guest"]
    assert (guest["name"], guest["coverArt"], [s["id"] for s in guest_songs]) == ("Coral Este", "ar-guest_9", ["s1", "s2"])
    assert data["ar-host"][0]["coverArt"] == "ar-host_1"
    # No portrait known for that id: no picture is invented, the view shows the initial.
    assert "coverArt" not in data["ar-plain"][0]
    assert not any(ident.startswith("credit-") for ident in data)


def test_homonyms_keep_their_own_artist_and_picture():
    listed = [{"id": "luna-1", "name": "Luna", "coverArt": "ar-luna-1_a"}, {"id": "luna-2", "name": "Luna"}]
    songs = [{"id": "a", "artist": "Luna", "artists": [{"id": "luna-1", "name": "Luna"}]},
             {"id": "b", "artist": "Luna", "artists": [{"id": "luna-2", "name": "Luna"}]},
             {"id": "c", "artist": "Luna", "artists": [{"id": "luna-3", "name": "Luna"}]}]
    data = artists.artist_index(listed, songs, {"luna-1": "ar-luna-1_a", "luna-3": "ar-luna-3_c"})
    assert {ident: ([s["id"] for s in rows], entry.get("coverArt")) for ident, (entry, rows) in data.items()} == {
        "luna-1": (["a"], "ar-luna-1_a"), "luna-2": (["b"], None), "luna-3": (["c"], "ar-luna-3_c")}


def test_artist_cache_is_scoped_to_session_and_current_folders(monkeypatch):
    artists._cache.clear()
    grants = {"a": "one", "b": "two"}
    searches = []

    async def request(verb, session, pairs):
        folder = grants[session["id"]]
        if verb == "getMusicFolders":
            return {"musicFolders": {"musicFolder": [{"id": folder}]}}
        if verb == "getArtists":
            return {}
        assert verb == "search3"
        if dict(pairs).get("artistCount") == "500":
            return {"searchResult3": {"artist": []}}
        searches.append(folder)
        return {"searchResult3": {"song": [{"id": folder, "artist": folder}]}}

    monkeypatch.setattr(artists.nd, "subsonic_request", request)

    async def check():
        a, b = {"id": "a"}, {"id": "b"}
        ident = next(iter(await artists.index(a)))
        assert (await artists.browse(a, ident))["artist"]["song"][0]["id"] == "one"
        with pytest.raises(HTTPException):
            await artists.browse(b, ident)
        grants["a"] = "three"
        with pytest.raises(HTTPException):
            await artists.browse(a, ident)
        assert searches == ["one", "two", "three"]
    asyncio.run(check())

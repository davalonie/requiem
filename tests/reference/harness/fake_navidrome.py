"""A deterministic Navidrome stand-in for reference captures (#74).

It answers the Subsonic and native calls Requiem 0.X makes, checks Subsonic token
authentication the way Navidrome does, keeps each user inside their own libraries
and records every call as an external effect. It is a plain ``httpx`` handler, so
the same object can sit behind ``httpx.MockTransport`` (in-process FastAPI) or a
loopback HTTP listener (the Rust server under test).
"""
from __future__ import annotations

import hashlib
import json
import re
from dataclasses import dataclass, field
from urllib.parse import parse_qsl

import httpx

HOST = "navidrome.reference.invalid"
ORIGIN = f"http://{HOST}"


class _Stream(httpx.SyncByteStream, httpx.AsyncByteStream):
    """An unread body, as a real server sends it: httpx reads ``content=`` bodies at once, and a relay
    using ``aiter_raw`` would then see a consumed stream."""

    def __init__(self, data: bytes, chunk: int = 16 * 1024):
        self.data, self.chunk = data, chunk

    def __iter__(self):
        for i in range(0, len(self.data), self.chunk):
            yield self.data[i:i + self.chunk]

    async def __aiter__(self):
        for i in range(0, len(self.data), self.chunk):
            yield self.data[i:i + self.chunk]


@dataclass
class User:
    id: str
    name: str
    password: str
    admin: bool
    libraries: list[int]


@dataclass
class Song:
    id: str
    library: int
    title: str
    artist: str
    album: str
    duration: int
    size: int
    artist_id: str
    content_key: str  # Same key in two libraries: the same stored file linked twice (#18).

    def payload(self) -> dict:
        return {"id": self.id, "title": self.title, "artist": self.artist, "album": self.album,
                "duration": self.duration, "size": self.size, "suffix": "m4a", "contentType": "audio/mp4",
                "artistId": self.artist_id, "albumId": f"al-{self.library}-{self.album}", "isrc": []}


@dataclass
class Playlist:
    id: str
    owner: str
    name: str
    songs: list[str]
    public: bool = False


@dataclass
class FakeNavidrome:
    users: dict[str, User]
    libraries: dict[int, str]
    songs: dict[str, Song]
    playlists: dict[str, Playlist] = field(default_factory=dict)
    starred: set[tuple[str, str]] = field(default_factory=set)
    calls: list[dict] = field(default_factory=list)
    available: bool = True
    scans: int = 0
    _next_playlist: int = 1

    # ── Content ────────────────────────────────────────────────────────────

    def audio(self, song: Song) -> bytes:
        """Deterministic bytes per stored file; linked copies share them."""
        seed = hashlib.sha256(song.content_key.encode()).digest()
        blocks = (song.size // len(seed)) + 1
        return (seed * blocks)[: song.size]

    # ── Transport ──────────────────────────────────────────────────────────

    def __call__(self, request: httpx.Request) -> httpx.Response:
        if not self.available:
            raise httpx.ConnectError("reference Navidrome is down", request=request)
        path = request.url.path
        pairs = parse_qsl(request.url.query.decode(), keep_blank_values=True)
        if request.headers.get("content-type", "").startswith("application/x-www-form-urlencoded"):
            # Navidrome reads Subsonic parameters from a form body too; 0.X sends playlist calls that way.
            pairs += parse_qsl(request.content.decode(), keep_blank_values=True)
        query = dict(pairs)
        user = None
        if path.startswith("/rest/"):
            user = self._subsonic_user(query)
        verb = path.removeprefix("/rest/").split(".")[0] if path.startswith("/rest/") else path
        self.calls.append({"verb": verb, "user": user.id if user else None,
                           "params": {k: v for k, v in sorted(query.items()) if k not in {"u", "t", "s", "v", "c", "f", "p"}}})
        if path == "/auth/login":
            return self._native_login(json.loads(request.content or b"{}"))
        if m := re.fullmatch(r"/api/user/([^/]+)", path):
            return self._native_user(request, m.group(1))
        if not path.startswith("/rest/"):
            return httpx.Response(404)
        if user is None:
            return self._error(40, "Wrong username or password")
        handler = getattr(self, "_v_" + verb, None)
        if handler is None:
            return self._error(0, f"verb {verb} not simulated")
        return handler(user, query, request)

    def _subsonic_user(self, query) -> User | None:
        for user in self.users.values():
            if user.name == query.get("u"):
                expected = hashlib.md5((user.password + query.get("s", "")).encode()).hexdigest()
                return user if query.get("t") == expected else None
        return None

    @staticmethod
    def _ok(**body) -> httpx.Response:
        return httpx.Response(200, json={"subsonic-response": {"status": "ok", "version": "1.16.1", **body}})

    @staticmethod
    def _error(code, message) -> httpx.Response:
        return httpx.Response(200, json={"subsonic-response": {"status": "failed", "version": "1.16.1",
                                                               "error": {"code": code, "message": message}}})

    def _visible(self, user: User, song_id: str) -> Song | None:
        song = self.songs.get(song_id)
        return song if song and song.library in user.libraries else None

    # ── Native API (login context) ─────────────────────────────────────────

    def _native_login(self, body) -> httpx.Response:
        for user in self.users.values():
            if user.name == body.get("username") and user.password == body.get("password"):
                return httpx.Response(200, json={"id": user.id, "token": f"native-{user.id}", "isAdmin": user.admin})
        return httpx.Response(401, json={"error": "Invalid username or password"})

    def _native_user(self, request, ident) -> httpx.Response:
        user = next((u for u in self.users.values() if u.id == ident), None)
        if user is None or request.headers.get("x-nd-authorization") != f"Bearer native-{ident}":
            return httpx.Response(401)
        return httpx.Response(200, json={"id": user.id, "userName": user.name, "isAdmin": user.admin, "libraries": [
            {"id": lib, "name": f"Library {lib}", "path": self.libraries[lib]} for lib in user.libraries]})

    # ── Subsonic verbs ─────────────────────────────────────────────────────

    def _v_ping(self, user, query, request):
        return self._ok()

    def _v_getUser(self, user, query, request):
        if query.get("username") != user.name and not user.admin:
            return self._error(50, "not authorized")
        return self._ok(user={"username": user.name, "adminRole": user.admin})

    def _v_getSong(self, user, query, request):
        song = self._visible(user, query.get("id", ""))
        if song is None:
            return self._error(70, "Song not found")
        starred = {"starred": "2026-12-01T12:00:00Z"} if (user.id, song.id) in self.starred else {}
        return self._ok(song={**song.payload(), **starred})

    def _v_getArtist(self, user, query, request):
        songs = [s for s in self.songs.values() if s.artist_id == query.get("id") and s.library in user.libraries]
        if not songs:
            return self._error(70, "Artist not found")
        return self._ok(artist={"id": songs[0].artist_id, "name": songs[0].artist, "albumCount": 1,
                                "album": list({a["id"]: a for a in map(self._album, songs)}.values())})

    @staticmethod
    def _album(song: Song) -> dict:
        # Navidrome names a cover after when it last changed: "al-<id>_<hex>" (see main.py in 0.X).
        return {"id": f"al-{song.library}-{song.album}", "name": song.album, "artist": song.artist,
                "coverArt": f"al-{song.library}{song.album}_5f3a"}

    def _v_getMusicFolders(self, user, query, request):
        return self._ok(musicFolders={"musicFolder": [{"id": lib, "name": f"Library {lib}"} for lib in user.libraries]})

    def _v_getAlbumList2(self, user, query, request):
        albums = {}
        for song in self.songs.values():
            if song.library in user.libraries:
                albums.setdefault(f"al-{song.library}-{song.album}", self._album(song))
        return self._ok(albumList2={"album": sorted(albums.values(), key=lambda a: a["id"])})

    def _v_getArtists(self, user, query, request):
        index: dict[str, dict] = {}
        for song in self.songs.values():
            if song.library in user.libraries:
                index.setdefault(song.artist[0].upper(), {})[song.artist_id] = {
                    "id": song.artist_id, "name": song.artist, "albumCount": 1}
        return self._ok(artists={"index": [{"name": k, "artist": list(v.values())} for k, v in sorted(index.items())]})

    def _v_search3(self, user, query, request):
        words = query.get("query", "").strip().casefold()
        songs = [s for s in self.songs.values() if s.library in user.libraries and words in s.title.casefold()]
        artists = list({s.artist_id: {"id": s.artist_id, "name": s.artist} for s in songs}.values())

        def page(items, kind):
            offset, count = int(query.get(f"{kind}Offset", 0)), int(query.get(f"{kind}Count", 20))
            return items[offset:offset + count]
        return self._ok(searchResult3={"song": [s.payload() for s in page(songs, "song")],
                                       "artist": page(artists, "artist"), "album": []})

    def _v_getCoverArt(self, user, query, request):
        ident = query.get("id", "")
        validators = {"ETag": f'"etag-{ident}"', "Last-Modified": "Tue, 01 Dec 2026 12:00:00 GMT"}
        if request.headers.get("if-none-match") == validators["ETag"]:
            return httpx.Response(304, headers=validators)
        image = b"\xff\xd8\xff" + hashlib.sha256(ident.encode()).digest()
        return httpx.Response(200, content=image, headers={**validators, "Content-Type": "image/jpeg"})

    def _scan_status(self, scanning: bool, scans: int) -> dict:
        return {"scanning": scanning, "count": len(self.songs), "lastScan": f"2026-12-01T12:00:{scans:02d}Z"}

    def _v_startScan(self, user, query, request):
        if not user.admin:
            return self._error(50, "not authorized")
        # Like Navidrome: the answer is the status as the scan starts, with the previous lastScan.
        self.scans += 1
        return self._ok(scanStatus=self._scan_status(True, self.scans - 1))

    def _v_getScanStatus(self, user, query, request):
        return self._ok(scanStatus=self._scan_status(False, self.scans))

    def _v_stream(self, user, query, request):
        song = self._visible(user, query.get("id", ""))
        if song is None:
            return self._error(70, "Song not found")
        data = self.audio(song)
        header = request.headers.get("range")
        if not header:
            return httpx.Response(200, stream=_Stream(data), headers={"Content-Type": "audio/mp4", "Accept-Ranges": "bytes",
                                                              "Content-Length": str(len(data))})
        m = re.fullmatch(r"bytes=(\d*)-(\d*)", header.strip())
        if not m or (not m.group(1) and not m.group(2)):
            return httpx.Response(416, headers={"Content-Range": f"bytes */{len(data)}"})
        if m.group(1):
            start = int(m.group(1))
            end = min(int(m.group(2)), len(data) - 1) if m.group(2) else len(data) - 1
        else:
            start, end = max(0, len(data) - int(m.group(2))), len(data) - 1
        if start >= len(data) or start > end:
            return httpx.Response(416, headers={"Content-Range": f"bytes */{len(data)}"})
        return httpx.Response(206, stream=_Stream(data[start:end + 1]), headers={
            "Content-Type": "audio/mp4", "Accept-Ranges": "bytes",
            "Content-Range": f"bytes {start}-{end}/{len(data)}", "Content-Length": str(end - start + 1)})

    def _v_getPlaylists(self, user, query, request):
        visible = [p for p in self.playlists.values() if p.owner == user.id or p.public]
        return self._ok(playlists={"playlist": [self._playlist_summary(p) for p in visible]})

    def _playlist_summary(self, p):
        owner = next(u.name for u in self.users.values() if u.id == p.owner)
        return {"id": p.id, "name": p.name, "owner": owner, "public": p.public, "songCount": len(p.songs)}

    def _v_getPlaylist(self, user, query, request):
        p = self.playlists.get(query.get("id", ""))
        if not p or (p.owner != user.id and not p.public):
            return self._error(70, "Playlist not found")
        entries = [self.songs[s].payload() for s in p.songs if self._visible(user, s)]
        return self._ok(playlist={**self._playlist_summary(p), "entry": entries})

    @staticmethod
    def _pairs(request):
        pairs = parse_qsl(request.url.query.decode())
        if request.headers.get("content-type", "").startswith("application/x-www-form-urlencoded"):
            pairs += parse_qsl(request.content.decode())
        return pairs

    def _v_createPlaylist(self, user, query, request):
        pairs = self._pairs(request)
        songs = [v for k, v in pairs if k == "songId" and self._visible(user, v)]
        if query.get("playlistId"):
            # Like Navidrome: with a playlist id, its owner replaces the songs.
            p = self.playlists.get(query["playlistId"])
            if not p or p.owner != user.id:
                return self._error(50, "not authorized")
            p.songs = songs
            return self._ok(playlist={**self._playlist_summary(p), "entry": []})
        ident = f"pl-{self._next_playlist}"
        self._next_playlist += 1
        self.playlists[ident] = Playlist(ident, user.id, query.get("name", ""), songs)
        return self._ok(playlist={**self._playlist_summary(self.playlists[ident]), "entry": []})

    def _v_updatePlaylist(self, user, query, request):
        p = self.playlists.get(query.get("playlistId", ""))
        if not p or p.owner != user.id:
            return self._error(50, "not authorized")
        pairs = self._pairs(request)
        if "name" in query:
            p.name = query["name"]
        removed = {int(v) for k, v in pairs if k == "songIndexToRemove" and v.isdigit()}
        p.songs = [s for i, s in enumerate(p.songs) if i not in removed]
        p.songs += [v for k, v in pairs if k == "songIdToAdd" and self._visible(user, v)]
        return self._ok()

    def _v_deletePlaylist(self, user, query, request):
        p = self.playlists.get(query.get("id", ""))
        if not p or p.owner != user.id:
            return self._error(50, "not authorized")
        del self.playlists[p.id]
        return self._ok()

    def _v_star(self, user, query, request):
        song = self._visible(user, query.get("id", ""))
        if song is None:
            return self._error(70, "Song not found")
        self.starred.add((user.id, song.id))
        return self._ok()

    def _v_unstar(self, user, query, request):
        self.starred.discard((user.id, query.get("id", "")))
        return self._ok()

    def _v_getStarred2(self, user, query, request):
        songs = [self.songs[s].payload() for u, s in sorted(self.starred) if u == user.id]
        return self._ok(starred2={"song": songs})

    def state(self) -> dict:
        """External state a backend may change: the comparator checks it like local data."""
        return {
            "playlists": [{"owner": p.owner, "name": p.name, "songs": p.songs, "public": p.public}
                          for p in sorted(self.playlists.values(), key=lambda p: (p.owner, p.name, p.id))],
            "starred": [{"user": u, "song": s} for u, s in sorted(self.starred)],
        }

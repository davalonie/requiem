"""Each song is kept once, in the common store; each library links the songs its user saved (#18)."""
import asyncio
import os
from pathlib import Path

import pytest

import db
from homelab import setup, store
from services import safe_files
from services import ytdlp_service as yt


@pytest.fixture
def music(tmp_path, monkeypatch):
    monkeypatch.setattr(db, "DB_PATH", tmp_path / "requiem.db")
    db.init_db()
    store.init()
    music = tmp_path / "music"
    for library in ("ana", "bob"):
        (music / library).mkdir(parents=True)
    monkeypatch.setattr(safe_files, "MUSIC_DIR", str(music))
    monkeypatch.setattr(yt, "MUSIC_DIR", str(music))
    monkeypatch.setenv("MUSIC_FREE_SPACE_RESERVE_BYTES", "0")
    monkeypatch.setattr(yt.tagger_service, "tag", lambda *args: None)
    downloads = []
    def stage(video, artist, title, source, cancel, directory):
        downloads.append(video)
        result = Path(directory) / "fixture.m4a"
        result.write_bytes(b"fictional audio " + video.encode())
        return str(result), {}
    monkeypatch.setattr(yt, "_download_staged", stage)
    return music, downloads


def save(music, library, video="abcdefghijk"):
    async def grant():
        return 7
    return Path(asyncio.run(yt.download_limited(video, "Vera Solano", "Lisboa", music_dir=str(music / library), authorize=grant)))


def stored(music):
    return sorted(p.name for p in (music / safe_files.STORE).iterdir())


def test_a_song_saved_by_two_people_is_kept_once_and_downloaded_once(music):
    music, downloads = music
    ana = save(music, "ana")
    bob = save(music, "bob")
    assert downloads == ["abcdefghijk"]                      # the second library links the stored copy
    assert stored(music) == ["youtube-abcdefghijk.m4a"]
    copy = music / safe_files.STORE / "youtube-abcdefghijk.m4a"
    assert ana.stat().st_ino == bob.stat().st_ino == copy.stat().st_ino and copy.stat().st_nlink == 3
    assert ana.parent == music / "ana" / "Vera Solano" and bob.parent == music / "bob" / "Vera Solano"


def test_a_library_sees_only_what_its_user_saved(music):
    music, _ = music
    save(music, "ana")
    assert not [p for p in (music / "bob").rglob("*") if p.is_file()]


def test_a_song_another_library_has_is_not_removed_until_it_is_the_last(music):
    music, _ = music
    ana, bob = save(music, "ana"), save(music, "bob")
    with pytest.raises(safe_files.SharedSong):
        safe_files.unlink_music(music / "ana", str(ana.relative_to(music / "ana")))
    assert ana.exists() and bob.exists() and stored(music) == ["youtube-abcdefghijk.m4a"]
    os.unlink(bob)    # bob's library no longer has it (here by hand: nothing in Requiem removes it yet)
    safe_files.unlink_music(music / "ana", str(ana.relative_to(music / "ana")))
    assert not ana.exists() and stored(music) == []


def test_saving_again_after_everyone_removed_it_downloads_it_again(music):
    music, downloads = music
    ana = save(music, "ana")
    safe_files.unlink_music(music / "ana", str(ana.relative_to(music / "ana")))
    save(music, "bob")
    assert downloads == ["abcdefghijk", "abcdefghijk"] and stored(music) == ["youtube-abcdefghijk.m4a"]


def test_a_file_hard_linked_outside_the_store_is_never_removed(music, tmp_path):
    music, _ = music
    elsewhere = tmp_path / "documents.txt"
    elsewhere.write_bytes(b"keep")
    os.link(elsewhere, music / "ana" / "song.m4a")
    with pytest.raises(ValueError):
        safe_files.unlink_music(music / "ana", "song.m4a")
    assert elsewhere.read_bytes() == b"keep" and (music / "ana" / "song.m4a").exists()


def test_uploads_are_not_shared_by_name(music, tmp_path):
    music, _ = music
    staged = tmp_path / "upload.mp3"
    staged.write_bytes(b"same bytes")
    a = Path(safe_files.publish(staged, music / "ana", "Grupo", "Tema"))
    b = Path(safe_files.publish(staged, music / "bob", "Grupo", "Tema"))
    assert a.stat().st_ino != b.stat().st_ino and len(stored(music)) == 2


def test_start_up_sweep_drops_only_copies_no_library_links(music):
    music, _ = music
    kept = save(music, "ana")
    store = music / safe_files.STORE
    (store / "youtube-zzzzzzzzzzz.m4a").write_bytes(b"orphan")
    (store / ".import-unfinished").write_bytes(b"partial")
    assert safe_files.sweep_store() == 2
    assert stored(music) == ["youtube-abcdefghijk.m4a"] and kept.exists()


def test_first_start_creates_the_store_private(tmp_path):
    setup.prepare(tmp_path, os.getuid(), os.getgid())
    assert (tmp_path / "music" / ".store").stat().st_mode & 0o777 == 0o700


def remove_through_api(monkeypatch, music, located, library_id=3, idle=True):
    """DELETE /api/track/{id} as an ordinary user whose library is music/bob (Navidrome library `library_id`)."""
    import httpx

    from routes import tracks
    async def access(sess):
        return library_id
    async def found(song_id):
        return located
    async def scanned(*args, **kwargs):
        return True
    def subsonic(request):   # what the Subsonic API reports: a made-up path, never the file's
        return httpx.Response(200, json={"subsonic-response": {"status": "ok", "song": {
            "id": "song-1", "title": "Lisboa", "path": "Vera Solano/Singles/Lisboa.m4a"}}})
    real = httpx.AsyncClient
    monkeypatch.setattr(tracks.httpx, "AsyncClient", lambda **kw: real(transport=httpx.MockTransport(subsonic), **kw))
    monkeypatch.setattr(tracks.navidrome_client, "require_library_access", access)
    monkeypatch.setattr(tracks.navidrome_client, "scan_until", scanned)
    async def ready(*args, **kwargs):
        return idle
    monkeypatch.setattr(tracks.navidrome_client, "wait_until_idle", ready)
    monkeypatch.setattr(tracks.accounts, "song_file", found)
    monkeypatch.setattr(tracks, "MUSIC_DIR", str(music))
    monkeypatch.setattr(tracks.db, "require_active_session", lambda sess: None)
    monkeypatch.setattr(tracks.db, "active_session", lambda sess: __import__("contextlib").nullcontext())
    sess = dict(user_id="bob-id", username="bob", salt="s", token="t", is_admin=False, library_path=str(music / "bob"))
    return asyncio.run(tracks.delete_track("song-1", sess))


def test_an_ordinary_user_removes_a_song_only_they_have_by_its_real_path(music, monkeypatch):
    music, _ = music
    bob = save(music, "bob")
    located = {"library_id": 3, "path": str(bob.relative_to(music / "bob"))}
    assert remove_through_api(monkeypatch, music, located) == {"ok": True}
    assert not bob.exists() and stored(music) == []


def test_a_song_someone_else_also_has_is_refused_and_kept(music, monkeypatch):
    from fastapi import HTTPException
    music, _ = music
    ana, bob = save(music, "ana"), save(music, "bob")
    located = {"library_id": 3, "path": str(bob.relative_to(music / "bob"))}
    with pytest.raises(HTTPException) as error:
        remove_through_api(monkeypatch, music, located)
    assert error.value.status_code == 423
    assert ana.exists() and bob.exists() and stored(music) == ["youtube-abcdefghijk.m4a"]


def test_a_song_of_another_library_is_never_removed(music, monkeypatch):
    from fastapi import HTTPException
    music, _ = music
    ana = save(music, "ana")
    located = {"library_id": 2, "path": str(ana.relative_to(music / "ana"))}   # ana's library, not bob's
    with pytest.raises(HTTPException) as error:
        remove_through_api(monkeypatch, music, located)
    assert error.value.status_code == 409 and ana.exists()


def test_nothing_is_removed_while_navidrome_is_scanning(music, monkeypatch):
    from fastapi import HTTPException
    music, _ = music
    bob = save(music, "bob")
    located = {"library_id": 3, "path": str(bob.relative_to(music / "bob"))}
    with pytest.raises(HTTPException) as error:
        remove_through_api(monkeypatch, music, located, idle=False)
    assert error.value.status_code == 503 and bob.exists()


def test_a_removal_never_falls_back_to_a_whole_library_scan(monkeypatch):
    from services import navidrome_client as nc
    scans, clock = [], [0.0]
    async def start(username, salt, token, targets=None):
        scans.append(targets)
    async def never():
        return False
    async def tick(seconds):
        clock[0] += seconds
    monkeypatch.setattr(nc, "start_scan", start)
    monkeypatch.setattr(nc.asyncio, "sleep", tick)
    asyncio.run(nc.scan_until("u", "s", "t", never, targets=["3:Vera Solano"], clock=lambda: clock[0], fallback=False))
    assert scans == [["3:Vera Solano"]]
    scans.clear()
    clock[0] = 0.0
    asyncio.run(nc.scan_until("u", "s", "t", never, targets=["3:Vera Solano"], clock=lambda: clock[0]))
    assert scans == [["3:Vera Solano"], None]     # other callers keep their fallback


def test_waiting_for_navidrome_gives_up_while_it_keeps_scanning(monkeypatch):
    from services import navidrome_client as nc
    clock = [0.0]
    async def scanning(client, verb, *args):
        return {"scanning": True}
    async def tick(seconds):
        clock[0] += seconds
    monkeypatch.setattr(nc, "_scan_call", scanning)
    assert asyncio.run(nc.wait_until_idle("u", "s", "t", timeout_s=5, clock=lambda: clock[0], sleep=tick)) is False

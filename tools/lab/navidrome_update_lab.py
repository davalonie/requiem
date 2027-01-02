"""Updating Navidrome under a working Requiem, and going back. Two people who share songs, with a real Navidrome.

  navidrome_update_lab.py FROM TO [time zone]     images, for example deluan/navidrome:0.64.2 deluan/navidrome:0.66.0

It looks at everything a person would miss (ids of songs, albums, artists and playlists, the order of the lists,
favourites, ratings, plays and when things were added) before the update, after it, after a full scan, after adding more
music, and after going back with the copy made before. It also says what the old version does with the new database.
"""
from __future__ import annotations

import json
import shutil
import sys
import time
import traceback
from datetime import datetime

import httpx
from library_lab import Report, wait
from real_stack import PASSWORD, Stack

SONGS = {"marea": ("Marea", "Faro Sur"), "brisa": ("Brisa", "Ola Lenta"), "duo": ("A dos voces", "Faro Sur & Ola Lenta"),
         "orilla": ("Orilla", "Lúa Norte"), "nueva": ("Llegó después", "Lúa Norte")}


def moment(text):
    """The instant a date names, whatever its time zone is written as."""
    return round(datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp(), 3) if text else None


def look(lab: Stack, who: str) -> dict:
    """Everything of one person, by id."""
    def of(song):
        return {"title": song["title"], "artist": song.get("artist"), "artistId": song.get("artistId"), "albumId": song.get("albumId"),
                "created": moment(song.get("created")), "starred": moment(song.get("starred")), "rating": song.get("userRating"),
                "plays": song.get("playCount"), "played": moment(song.get("played"))}

    songs = {s["id"]: of(s) for s in lab.songs(who)}
    albums = lab.sub(who, "getAlbumList2", type="newest", size=500)["albumList2"].get("album", [])
    starred = lab.sub(who, "getStarred2")["starred2"]
    lists = {}
    for p in lab.sub(who, "getPlaylists").get("playlists", {}).get("playlist", []):
        whole = lab.sub(who, "getPlaylist", id=p["id"])["playlist"]
        lists[p["id"]] = {"name": p["name"], "songs": [s["id"] for s in whole.get("entry", [])], "changed": moment(p["changed"]), "created": moment(p["created"])}
    artists = [a["id"] for i in lab.sub(who, "getArtists")["artists"].get("index", []) for a in i["artist"]]
    mixed = {}
    for p in lab.call(who, "GET", "/api/mixed-playlists").json()["playlists"]:
        mixed[p["id"]] = {"name": p["name"], "songs": [i["track"]["source_id"] for i in lab.call(who, "GET", f"/api/mixed-playlists/{p['id']}").json()["items"]]}
    return {"songs": songs, "newest": [a["id"] for a in albums], "albums": {a["id"]: {"name": a["name"], "created": moment(a["created"])} for a in albums},
            "artists": sorted(artists), "starred": {k: sorted(x["id"] for x in starred.get(k, [])) for k in ("song", "album", "artist")},
            "playlists": lists, "mixed": mixed, "me": lab.call(who, "GET", "/api/me").json()["userId"],
            "history": lab.call(who, "GET", "/api/listening/summary?period=always").json()["count"]}


def difference(before, after, path="") -> list[str]:
    if isinstance(before, dict) and isinstance(after, dict):
        out = []
        for key in sorted({*before, *after}, key=str):
            if key not in before or key not in after:
                out.append(f"{path}/{key}: {'appears' if key in after else 'is gone'}")
            else:
                out += difference(before[key], after[key], f"{path}/{key}")
        return out
    # The new database keeps dates in whole milliseconds.
    if isinstance(before, float) and isinstance(after, float) and abs(before - after) < .002:
        return []
    return [] if before == after else [f"{path}: {before!r} -> {after!r}"]


def apart(before, after) -> list[str]:
    """What changed, leaving out when each album was added, which has a new rule (`added`)."""
    return [d for d in difference(before, after) if "/newest" not in d and not ("/albums/" in d and "/created" in d)]


def added(person) -> list[str]:
    """Since 0.65.0 an album was added when its songs came to the library, and not when their files were made, which for
    a song that somebody shares is long before. What does not follow it."""
    albums, wrong = person["albums"], []
    for ident, album in albums.items():
        songs = [s["created"] for s in person["songs"].values() if s["albumId"] == ident]
        if not any(abs(album["created"] - at) < .002 for at in songs):
            wrong.append(f"{album['name']}: {album['created']} {songs}")
    dates = [albums[i]["created"] for i in person["newest"]]
    return wrong + ([] if dates == sorted(dates, reverse=True) else [f"order: {dates}"])


def scan(lab: Stack, full: bool):
    """A scan as Navidrome's administrator, until it ends."""
    auth = {"u": "requiem-admin", "p": lab.technical, "v": "1.16.1", "c": "lab", "f": "json"}
    httpx.get(f"{lab.nd}/rest/startScan", params={**auth, **({"fullScan": "true"} if full else {})}, timeout=60)
    def idle():
        return not httpx.get(f"{lab.nd}/rest/getScanStatus", params=auth, timeout=30).json()["subsonic-response"]["scanStatus"]["scanning"]
    time.sleep(.5)
    assert wait(idle, 60, .3)


def everybody(lab):
    return {who: look(lab, who) for who in ("ana", "bruno")}


def version(lab):
    return httpx.get(f"{lab.nd}/rest/ping", params={"u": "requiem-admin", "p": lab.technical, "v": "1.16.1", "c": "lab", "f": "json"}).json()["subsonic-response"]["serverVersion"]


def walk(lab: Stack, old: str, new: str, report: Report) -> None:
    check = report.check
    lab.people("ana", "bruno")
    ana = lab.save("ana", "marea", "brisa", "duo")
    bruno = lab.save("bruno", "brisa", "orilla")
    keep = lab.sub("ana", "createPlaylist", name="Mareas")["playlist"]["id"]
    for key in ("duo", "marea", "brisa"):
        lab.sub("ana", "updatePlaylist", playlistId=keep, songIdToAdd=ana[key])
    give = lab.sub("ana", "createPlaylist", name="De las dos")["playlist"]["id"]
    for key in ("marea", "duo"):
        lab.sub("ana", "updatePlaylist", playlistId=give, songIdToAdd=ana[key])
    lab.call("ana", "POST", f"/api/playlists/{give}/share", json={"name": "bruno"}).raise_for_status()
    check("bruno gets the shared songs in his library", wait(lambda: len(lab.songs("bruno")) == 4, 30, .5), [s["title"] for s in lab.songs("bruno")])
    albums = {a["name"]: a["id"] for a in lab.sub("ana", "getAlbumList2", type="newest", size=50)["albumList2"]["album"]}
    singer = next(s for s in lab.songs("ana") if s["id"] == ana["marea"])["artistId"]
    for thing in ({"id": ana["marea"]}, {"albumId": next(iter(albums.values()))}, {"artistId": singer}):
        lab.sub("ana", "star", **thing)
    lab.sub("bruno", "star", id=bruno["orilla"])
    lab.sub("ana", "setRating", id=ana["brisa"], rating=4)
    for who, song in (("ana", ana["marea"]), ("ana", ana["marea"]), ("bruno", bruno["orilla"])):
        lab.sub(who, "scrobble", id=song, submission="true")
    for path in lab.music.rglob("*.mp3"):
        report.measures["hard links"] = max(report.measures.get("hard links", 0), path.stat().st_nlink)
    before = everybody(lab)
    report.measures["from"] = version(lab)
    check("there is something to lose", len(before["ana"]["songs"]) == 3 and before["ana"]["starred"]["artist"] and before["ana"]["playlists"][keep]["songs"]
          and len(before["ana"]["mixed"]) == 1 and len(before["bruno"]["mixed"]) == 1, before["ana"])

    # The copy of the guide, with everything stopped, and the update.
    lab.stop_server()
    lab.stop_navidrome()
    shutil.copytree(lab.temp / "nd-data", lab.temp / "nd-copy")
    began = time.monotonic()
    lab.start_navidrome(new)
    report.measures["first_start_s"] = round(time.monotonic() - began, 1)
    lab.start_server()
    report.measures["to"] = version(lab)
    now = everybody(lab)
    same = apart(before, now)
    check("after the update nothing changes", not same, same)
    check("each album has the date its songs came, in that order", not added(now["ana"]) + added(now["bruno"]), added(now["ana"]) + added(now["bruno"]))
    report.measures["albums that move"] = [d for d in difference(before, now) if "/newest" in d]
    scan(lab, False)
    now = everybody(lab)
    same = apart(before, now)
    check("nor after a quick scan", not same, same)
    scan(lab, True)
    now = everybody(lab)
    same = apart(before, now)
    check("nor after a full scan", not same, same)
    lab.save("ana", "nueva")
    after = everybody(lab)
    names = [after["ana"]["albums"][i]["name"] for i in after["ana"]["newest"]]
    newest = max(after["ana"]["songs"].values(), key=lambda s: s["created"])["title"]
    check("a song saved now is the last one added", newest == "Llegó después", (newest, names))
    check("and nothing else moves", not apart(before["bruno"], after["bruno"]), apart(before["bruno"], after["bruno"]))
    lab.call("ana", "POST", "/api/admin/accounts", json={"username": "carla", "password": PASSWORD.format("carla")}).raise_for_status()
    lab.login("carla")
    check("a new person has a library and music", list(lab.save("carla", "duo")) == ["duo"] and len(lab.songs("carla")) == 1)
    words = lab.navidrome_log()
    report.measures["warnings"] = [line[-260:] for line in words.splitlines() if "level=error" in line or "level=fatal" in line][:8]

    # Going back. First without the copy, to know what happens to who forgets it.
    lab.stop_server()
    lab.stop_navidrome()
    shutil.copytree(lab.temp / "nd-data", lab.temp / "nd-new")
    try:
        lab.start_navidrome(old)
        lab.start_server()
        report.measures["old_version_new_database"] = difference(before["ana"], look(lab, "ana"))[:12]
    except Exception as error:
        said = [line[-230:] for line in lab.navidrome_log().splitlines() if "level=error" in line or "level=fatal" in line]
        answer = httpx.get(f"{lab.nd}/rest/getAlbumList2", params={"type": "newest", "u": "requiem-admin", "p": lab.technical, "v": "1.16.1", "c": "lab", "f": "json"})
        report.measures["old_version_new_database"] = [f"{type(error).__name__}: {str(error)[-300:]}", answer.text[:200], *said[:3]]
    lab.stop_server()
    lab.stop_navidrome()
    shutil.rmtree(lab.temp / "nd-data")
    shutil.copytree(lab.temp / "nd-copy", lab.temp / "nd-data")
    lab.start_navidrome(old)
    lab.start_server()
    gone = difference(before["bruno"], look(lab, "bruno"))
    back = difference(before["ana"], look(lab, "ana"))
    check("going back with the copy, everybody has what they had", not gone and not [d for d in back if "appears" not in d], {"ana": back, "bruno": gone})


def main(argv: list[str]) -> int:
    old, new, zone = argv[0], argv[1], argv[2] if len(argv) > 2 else "UTC"
    report = Report()
    with Stack(SONGS, image=old, timezone=zone) as lab:
        try:
            walk(lab, old, new, report)
        except Exception as error:  # A crash is a failed run, reported with what passed before it.
            report.check("the lab ran to the end", False, f"{type(error).__name__}: {error} {traceback.format_exc()[-700:]}")
    print(json.dumps({"checks": report.checks, "measures": report.measures}, ensure_ascii=False, indent=1))
    return 1 if report.failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

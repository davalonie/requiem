"""Songs that come back after losing the music folder (#101): a real Navidrome, the built server and a browser.

    PLAYWRIGHT_BROWSERS_PATH=... ../../.venv/bin/python recover_lab.py [chromium|webkit] [folder for pictures]

Two people share songs; everything in the music folder is lost; each one asks for theirs, one of them from the page, with a
restart half way. Their ids, playlists, favourites and stars have to be the same. YouTube is the helper's fake, and the server
keeps its real pace, so it takes some minutes. Prints the checks and exits non-zero when one fails.
"""
from __future__ import annotations

import json
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

from library_lab import Report
from playwright.sync_api import sync_playwright
from real_stack import PASSWORD, Proxy, Stack, Vite, wait

VIDEOS = {"lostMarea01": "Marea", "lostBrisa01": "Brisa", "lostOrilla1": "Orilla", "lostFaro001": "Faro"}


def main(argv: list[str]) -> int:
    engine, pictures = argv[0] if argv else "chromium", Path(argv[1]) if len(argv) > 1 else None
    report = Report()
    check = report.check
    lab = Stack({"own": ("Maqueta", "Ana")})
    with Vite() as vite, sync_playwright() as play:
        proxy = Proxy(lab.port, vite.port)
        lab.origin = proxy.base
        with lab:
            lab.people("ana", "bruno")

            def state(who="ana"):
                return lab.call(who, "GET", "/api/recover").raise_for_status().json()

            def download(who, video, title):
                job = lab.call(who, "POST", "/api/download", json={"videoId": video, "artist": "Ola Lenta", "title": title}).raise_for_status().json()["jobId"]
                assert wait(lambda: lab.call(who, "GET", f"/api/status/{job}").json()["status"] == "done", 60, .3), title

            for video, title in VIDEOS.items():
                download("ana", video, title)
            download("bruno", "lostMarea01", "Marea")
            lab.save("ana", "own")
            # One whose file had another format, as years ago: it comes back as the provider gives it now.
            facts = sqlite3.connect(lab.temp / "data/requiem.db", timeout=20)
            old, = facts.execute("SELECT path FROM publication_intents WHERE source='youtube:lostFaro001'").fetchone()
            root = next(p for p in lab.music.iterdir() if (p / old).exists())
            stored = lab.music / ".store/youtube-lostFaro001.m4a"
            subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-i", root / old, "-map", "0:a", "-c:a", "libopus",
                            *[x for k, v in {"title": "Faro", "artist": "Ola Lenta", "album": "Álbum del proveedor"}.items() for x in ("-metadata:s:a", f"{k}={v}")],
                            (root / old).with_suffix(".opus")], check=True)
            (root / old).unlink()
            stored.unlink()
            stored.with_suffix(".opus").hardlink_to((root / old).with_suffix(".opus"))
            with facts:
                facts.execute("UPDATE publication_intents SET path=? WHERE source='youtube:lostFaro001'", (old[:-4] + ".opus",))
            lab.call("ana", "POST", "/api/rescan")
            assert wait(lambda: sorted(s["suffix"] for s in lab.songs("ana")) == ["m4a", "m4a", "m4a", "mp3", "opus"], 30, .5), lab.songs("ana")

            ids = {s["title"]: s["id"] for s in lab.songs("ana")}
            made = lab.sub("ana", "createPlaylist", name="Costa", songId=[ids[t] for t in ("Orilla", "Marea", "Faro", "Brisa")])
            lab.call("ana", "POST", f"/api/playlists/{made['playlist']['id']}/share", json={"name": "bruno"}).raise_for_status()
            shared_list = next(p["id"] for p in lab.call("bruno", "GET", "/api/mixed-playlists").json()["playlists"] if p["name"] == "Costa")
            check("bruno gets the songs of the shared playlist", wait(lambda: len(lab.songs("bruno")) == 4, 40, .5), len(lab.songs("bruno")))
            for who, title in (("ana", "Marea"), ("ana", "Faro"), ("bruno", "Brisa")):
                song = next(s["id"] for s in lab.songs(who) if s["title"] == title)
                lab.sub(who, "star", id=song)
                lab.sub(who, "setRating", id=song, rating=4)

            def kept(who):
                songs = {s["title"]: (s["id"], s.get("userRating"), bool(s.get("starred")), s.get("album"), s.get("track")) for s in lab.songs(who)}
                found = lab.call(who, "GET", f"/api/mixed-playlists/{shared_list}").raise_for_status().json()
                return {"songs": dict(sorted(songs.items())), "playlist": [(i["track"]["title"], i["track"]["source_id"]) for i in found["items"]]}
            before = {who: kept(who) for who in ("ana", "bruno")}
            check("nothing is missing before", [state(w)["missing"] for w in before] == [0, 0])

            # The music is gone; the copy brings back the accounts, Requiem's database and Navidrome's.
            facts.close()
            lab.stop_server()
            lab.stop_navidrome()
            for path in lab.music.iterdir():
                shutil.rmtree(path)
            (lab.temp / "downloads.log").unlink()
            lab.start_navidrome()
            lab.start_server()
            check("their songs are missing", [state(w)["missing"] for w in before] == [4, 4], [state(w)["missing"] for w in before])
            lab.call("ana", "POST", "/api/rescan")
            time.sleep(3)
            found = lab.call("ana", "GET", "/api/recover/songs").raise_for_status().json()
            check("with their titles, and the one that was not of YouTube apart", [s["title"] for s in found["songs"]] == sorted(VIDEOS.values())
                  and not any(s["earlier"] for s in found["songs"]) and [s["title"] for s in found["without"]] in ([], ["Maqueta"]) and found["empty"], found)
            report.measures["without"] = found["without"]
            shared = lab.call("bruno", "GET", "/api/recover/songs").raise_for_status().json()
            check("bruno's list has those the playlist brought", [s["title"] for s in shared["songs"]] == sorted(VIDEOS.values()), shared)

            browser = getattr(play, engine).launch()
            page = browser.new_context(locale="es-ES", viewport={"width": 1180, "height": 860}).new_page()
            said = []
            page.on("pageerror", lambda e: said.append(str(e)))
            page.goto(proxy.base)
            page.wait_for_selector("input[type=password]", timeout=20000)
            fields = page.locator("form input")
            fields.nth(0).fill("ana")
            fields.nth(1).fill(PASSWORD.format("ana"))
            fields.nth(1).press("Enter")
            page.wait_for_selector("#view", timeout=20000)

            def shot(name):
                if pictures:
                    page.screenshot(path=str(pictures / f"{engine}-{name}.png"))
                    page.set_viewport_size({"width": 390, "height": 844})
                    page.wait_for_timeout(300)
                    wide = page.evaluate("document.documentElement.scrollWidth > innerWidth")
                    page.screenshot(path=str(pictures / f"{engine}-{name}-phone.png"))
                    page.set_viewport_size({"width": 1180, "height": 860})
                    check(f"{name}: nothing overflows on a phone", not wide)

            page.get_by_role("button", name="Biblioteca", exact=True).first.click()
            page.get_by_text("Faltan 4 canciones").wait_for(timeout=20000)
            shot("library")
            page.get_by_role("button", name="Ver cuáles").click()
            start = page.get_by_role("button", name="Recuperar 4 canciones")
            start.wait_for(timeout=20000)
            check("an empty folder has to be confirmed", start.is_disabled())
            shot("list")
            page.get_by_label("La música se ha perdido de verdad").check()
            page.get_by_role("checkbox", name="Brisa").uncheck()
            page.get_by_role("button", name="Recuperar 3 canciones").click()
            page.get_by_text("Recuperando: quedan").wait_for(timeout=20000)
            page.wait_for_timeout(1500)
            shot("going")
            check("one comes back", wait(lambda: state()["done"] >= 1, 60, .5), state())

            lab.stop_server()
            lab.start_server()
            lab.login("ana")
            lab.login("bruno")
            check("after a restart it waits for her", state()["state"] == "paused" and state()["waiting"] >= 1, state())
            page.reload()
            page.wait_for_selector("#view", timeout=20000)
            page.get_by_role("button", name="Seguir").click(timeout=20000)
            check("and goes on to the end", wait(lambda: state()["state"] == "idle", 180, 1), state())
            page.get_by_text("Han vuelto 3 canciones").wait_for(timeout=20000)
            shot("done")
            check("what she left out is not missing", state()["missing"] == 0 and state()["done"] == 3, state())
            check("bruno has them too, without asking", state("bruno")["missing"] == 1 and len(lab.songs("bruno")) == 3, [state("bruno"), lab.songs("bruno")])
            lab.call("bruno", "POST", "/api/recover", json={"leave": []}).raise_for_status()
            check("the one she left out comes back with bruno's", wait(lambda: state("bruno")["state"] == "idle", 60, 1) and state("bruno")["done"] == 1, state("bruno"))
            asked = (lab.temp / "downloads.log").read_text().split()
            check("each video is asked for once", sorted(asked) == sorted(VIDEOS), asked)

            # A whole scan, as Navidrome does on its own: nobody is given anybody else's song.
            lab.call("ana", "POST", "/api/rescan")
            del before["ana"]["songs"]["Maqueta"]
            for who in before:
                check(f"{who}: same ids, tags, stars, favourites and playlists", wait(lambda who=who: kept(who) == before[who], 30, 1), [before[who], kept(who)])
            links = {p.stat().st_ino for p in lab.music.rglob("*.m4a")}
            check("one copy on disk of each song", len(links) == len(VIDEOS), len(links))

            # YouTube asks for fewer requests, and one video is gone.
            download("ana", "lostDuna001", "Duna")
            download("ana", "lostNiebla1", "Niebla")
            was = {s["title"]: s["id"] for s in lab.songs("ana")}
            lab.stop_server()
            with sqlite3.connect(lab.temp / "data/requiem.db") as facts:
                facts.execute("UPDATE publication_intents SET source='youtube:goneDuna001' WHERE source='youtube:lostDuna001'")
                facts.execute("UPDATE publication_intents SET source='youtube:blockNiebl1' WHERE source='youtube:lostNiebla1'")
            for path in [*lab.music.rglob("*Duna*"), *lab.music.rglob("*Niebla*")]:
                path.unlink()
            lab.start_server()
            lab.login("ana")
            lab.call("ana", "POST", "/api/rescan")
            time.sleep(3)
            page.reload()
            page.get_by_role("button", name="Recuperar 2 canciones").click(timeout=20000)
            page.get_by_text("YouTube ha pedido ir más despacio").wait_for(timeout=60000)
            left = state()["wait"]["until"] - time.time()
            check("YouTube's limit: a quarter of an hour without asking", 800 < left <= 900, left)
            page.get_by_role("button", name="Buscar otra versión").wait_for()
            shot("waiting")
            page.get_by_role("button", name="Pausar").click()
            page.get_by_text("En pausa").wait_for(timeout=20000)
            lab.call("ana", "POST", "/api/recover/goneDuna001", json={"with": "lostDuna002"}).raise_for_status()
            check("another version waits its turn", state()["waiting"] == 2 and not state()["failed"], state())
            lab.stop_server()
            lab.start_server()
            lab.login("ana")
            lab.call("ana", "PUT", "/api/recover", json={"on": True}).raise_for_status()
            check("both come back", wait(lambda: state()["state"] == "idle", 90, 1) and state()["done"] == 2, state())
            check("as the same songs, also with another video", wait(lambda: {s["title"]: s["id"] for s in lab.songs("ana")} == was, 30, 1),
                  [was, {s["title"]: s["id"] for s in lab.songs("ana")}])
            lab.call("ana", "DELETE", f"/api/track/{was['Duna']}").raise_for_status()
            check("removing a song does not make it missing", state()["missing"] == 0, state())
            check("no errors in the page", not said, said)
            report.measures["server"] = (lab.temp / "server.log").read_text()[-1500:]
            browser.close()
    print(json.dumps({"checks": report.checks, "measures": report.measures}, ensure_ascii=False, indent=1))
    return 1 if report.failed else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

"""The iPhone app (#55) in a window of Linux, against the real server and a real Navidrome 0.66.0.

    python tools/lab/phone_app_lab.py path/to/requiem-server path/to/app [pictures folder [use | away | people]]

The app is the iPhone's, built with the feature `phone-lab`: the same page, orders, session and downloads, with libmpv in the
place of AVPlayer (docs/multiplatform/ios.md says how to build it). A browser driver presses, and a port of the app says
what an iPhone would: the lock screen, a call, mobile data. What only iOS has is tried in its simulator (app-ios.yml).
"""
from __future__ import annotations

import base64
import json
import socket
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import httpx
from desktop_app_lab import PASSWORD, SECONDS, SONGS, Desk, lab
from library_lab import ROOT, Report, free_port, wait

TITLES = [s[0] for s in SONGS]


class Phone:
    """The app, with the eyes and the finger of a person."""

    def __init__(self, desk: Desk):
        self.desk, self.driver, self.says = desk, free_port(), free_port()
        self.http = httpx.Client(base_url=f"http://127.0.0.1:{self.driver}", timeout=60)
        desk.run("bash", "-c", f"TAURI_WEBVIEW_AUTOMATION=true REQUIEM_LAB_PORT={self.says} "
                 f"exec WebKitWebDriver --port={self.driver} >>{desk.home}/app.log 2>&1", detach=True)
        wait(lambda: self.http.get("/status").status_code == 200, 15, 0.2)
        self.session = None

    def ask(self, method: str, path: str, body=None):
        answer = self.http.request(method, f"/session/{self.session}{path}", json=body if body is not None else {} if method == "POST" else None)
        value = answer.json()["value"]
        if answer.is_error:
            raise RuntimeError(f"{path}: {value.get('error')} {value.get('message')}")
        return value

    def open(self) -> None:
        options = {"binary": str(self.desk.app), "args": []}
        answer = self.http.post("/session", json={"capabilities": {"alwaysMatch": {"webkitgtk:browserOptions": options}}}).json()
        if "sessionId" not in answer["value"]:
            raise RuntimeError(f"the app did not open: {answer}")
        self.session = answer["value"]["sessionId"]

    def quit(self) -> None:
        """As iOS ends it: with no time to say anything."""
        self.desk.run("pkill", "-KILL", "-f", str(self.desk.app))
        try:
            self.http.delete(f"/session/{self.session}")
        except httpx.HTTPError:
            pass
        wait(lambda: not self.desk.alive(), 8, 0.2)

    def js(self, script: str, *args):
        return self.ask("POST", "/execute/sync", {"script": script, "args": list(args)})

    def order(self, command: str, **data):
        """What the page itself would ask the app."""
        said = self.ask("POST", "/execute/async", {"args": [command, data], "script":
                        "const done = arguments[2]; window.__TAURI_INTERNALS__.invoke(arguments[0], arguments[1])"
                        ".then(value => done({value}), error => done({error: String(error)}))"})
        if "error" in said:
            raise RuntimeError(f"{command}: {said['error']}")
        return said.get("value")

    def find(self, xpath: str) -> str | None:
        """The last one that is drawn: what opens over the rest comes after it."""
        found = self.js("""const all = document.evaluate(arguments[0], document.body, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
            for (let i = all.snapshotLength - 1; i >= 0; i--) {
              const box = all.snapshotItem(i).getBoundingClientRect();
              if (box.width && box.height && all.snapshotItem(i).checkVisibility({visibilityProperty: true})) {
                all.snapshotItem(i).scrollIntoView({block: "center"});
                return all.snapshotItem(i);
              }
            }
            return null;""", xpath)
        return next(iter(found.values())) if found else None

    def press(self, xpath: str, seconds: float = 8) -> None:
        found = []
        if not wait(lambda: found.append(self.find(xpath)) or found[-1], seconds, 0.2):
            self.picture(f"nothing-{self.driver}")
            print(self.js("return document.body.innerText")[:1500], file=sys.stderr)
            raise RuntimeError("nothing to press: " + xpath)
        try:
            self.ask("POST", f"/element/{found[-1]}/click")
        except RuntimeError as e:
            self.picture(f"covered-{self.driver}")
            raise RuntimeError(f"{xpath}: {e}") from None

    def named(self, *names: str, seconds: float = 8) -> None:
        """A button with one of these names, or that says it."""
        self.press(" | ".join(f'//*[self::button or self::a or @role="button" or @role="menuitem"][@aria-label="{n}" or normalize-space()="{n}"]' for n in names), seconds)

    def touch(self, text: str) -> None:
        """What says it, wherever it is."""
        says = f'contains(normalize-space(), "{text}")'
        self.press(f"//*[{says} and not(*[{says}])]")

    def type(self, selector: str, text: str) -> None:
        element = next(iter(self.ask("POST", "/element", {"using": "css selector", "value": selector}).values()))
        self.ask("POST", f"/element/{element}/clear")
        self.ask("POST", f"/element/{element}/value", {"text": text})

    def sees(self, text: str) -> bool:
        return text in (self.js("return document.body.innerText") or "")

    def picture(self, name: str) -> None:
        (self.desk.pictures / f"{name}.png").write_bytes(base64.b64decode(self.ask("GET", "/screenshot")))

    def now(self) -> dict:
        said = self.order("player_snapshot", revision=None)
        queue = [s["title"] for s in said.pop("queue")]
        said["title"] = queue[said["index"]] if said["index"] >= 0 else None
        said["titles"] = queue
        said["plays"] = [queue[i] for i in said["playOrder"]]
        return said

    def sounds(self, title: str, seconds: float = 10) -> bool:
        """It is that song, and it moves."""
        def moving():
            one = self.now()
            time.sleep(0.4)
            two = self.now()
            return two["title"] == title and two["playing"] and two["position"] > one["position"] > 0
        return wait(moving, seconds, 0.1)

    def do(self, action: str, **data):
        return self.order("player_command", action=action, data=data)

    def phone_says(self, **said) -> None:
        with socket.create_connection(("127.0.0.1", self.says), 5) as door:
            door.sendall((json.dumps(said) + "\n").encode())

    def button(self, name: str, **more) -> None:
        self.phone_says(type="pressed", button=name, **more)

    def sign_in(self, base: str, name: str, password: str) -> None:
        wait(lambda: self.js("return !!document.querySelector('input[type=password]')"), 15, 0.2)
        self.type("input[type=url], input[inputmode=url], form input, input", base)
        self.type("input[autocomplete=username]", name)
        self.type("input[type=password]", password)
        self.press('//button[normalize-space()="Entrar"]')


def songs_of(api: httpx.Client) -> dict[str, dict]:
    said = api.get("/api/library/search3", params={"query": "", "songCount": 9}).json()
    return {s["title"]: s for s in said["subsonic-response"]["searchResult3"]["song"]}


def signed(phone: Phone, base: str) -> bool:
    phone.open()
    phone.sign_in(base, "ana", PASSWORD)
    return wait(lambda: phone.js("return !!document.querySelector('nav')"), 15, 0.2)


def use(report: Report, desk: Desk, base: str, api: httpx.Client, serve) -> None:
    check, phone, songs = report.check, Phone(desk), songs_of(api)
    began = time.monotonic()
    phone.open()
    check("without an account it asks for one", wait(lambda: phone.js("return !!document.querySelector('input[type=password]')"), 15, 0.1))
    report.measures["openSeconds"] = round(time.monotonic() - began, 1)
    phone.picture("1-login")
    phone.sign_in(base, "ana", "not-her-password")
    check("a wrong password is said", wait(lambda: phone.sees("Usuario o contraseña incorrectos"), 10, 0.2))
    phone.sign_in(base, "ana", PASSWORD)
    check("it opens the library", wait(lambda: phone.js("return !!document.querySelector('nav')"), 15, 0.2))
    time.sleep(2)
    phone.picture("2-home")

    phone.named("Biblioteca")
    phone.named("Playlists")
    phone.touch("Para el viaje")
    check("the playlist opens with its songs", wait(lambda: phone.sees("Faros apagados"), 8, 0.2))
    phone.picture("3-playlist")
    pressed = time.monotonic()
    phone.touch("Bajamar")
    check("a song sounds", phone.sounds("Bajamar"), phone.now())
    report.measures["playSeconds"] = round(time.monotonic() - pressed, 1)
    now = phone.now()
    check("with the whole list behind it", now["titles"] == TITLES and now["duration"] // 1000 == SECONDS, now)
    check("from the list it was in", now["playlistKind"] == "local" and now["playlist"], now)
    check("and the small player says it", phone.js("return document.querySelector('#mini-player')?.innerText.includes('Bajamar')"))

    phone.do("seek", fraction=0.93)
    check("the next one follows by itself", phone.sounds("Lisboa", 12), phone.now())
    phone.button("next")
    check("the lock screen passes a song", phone.sounds("Faros apagados"), phone.now())
    phone.button("seek", positionMs=20_000)
    check("and goes to a second", wait(lambda: phone.now()["position"] >= 20_000, 4, 0.1), phone.now())
    phone.button("previous")
    check("after three seconds, back starts the song again", wait(lambda: phone.now()["position"] < 3_000, 4, 0.1) and phone.now()["title"] == "Faros apagados", phone.now())
    phone.button("previous")
    check("and at its start, goes to the one before", phone.sounds("Lisboa"), phone.now())
    phone.button("pause")
    check("it pauses", wait(lambda: not phone.now()["playing"], 4, 0.1))
    held = phone.now()["position"]
    time.sleep(1.2)
    check("and stays there", phone.now()["position"] == held, [held, phone.now()["position"]])
    phone.button("toggle")
    check("the headphones go on", phone.sounds("Lisboa"))

    phone.phone_says(type="interrupted", reason="focus")
    check("a call stops it", wait(lambda: not phone.now()["playing"], 4, 0.1))
    phone.button("play")
    check("and it comes back after", phone.sounds("Lisboa"))
    phone.phone_says(type="interrupted", reason="noisy")
    check("unplugging the headphones stops it", wait(lambda: not phone.now()["playing"], 4, 0.1))
    phone.do("toggle")
    check("Play goes on", phone.sounds("Lisboa"))

    extra = songs["Último tren"]
    token = phone.do("playNext", track=extra)["token"]
    check("a song plays next", phone.now()["plays"][:3] == ["Bajamar", "Lisboa", "Último tren"], phone.now()["plays"])
    phone.do("undo", token=token)
    check("and it is undone", phone.now()["plays"] == TITLES, phone.now()["plays"])
    phone.do("move", index=3, to=2)
    check("a song is moved", phone.now()["plays"] == ["Bajamar", "Lisboa", "Último tren", "Faros apagados"], phone.now()["plays"])
    now = phone.now()
    phone.do("remove", index=now["titles"].index("Último tren"))
    check("and removed", phone.now()["plays"] == ["Bajamar", "Lisboa", "Faros apagados"], phone.now()["plays"])
    phone.do("repeat")
    check("repeat one", phone.now()["repeat"] == "one")
    phone.do("repeat"), phone.do("repeat")
    phone.do("shuffle")
    now = phone.now()
    check("shuffle keeps the song that sounds", now["shuffle"] and now["title"] == "Lisboa" and now["playing"], now)
    phone.do("shuffle")
    check("and gives the order back", phone.now()["plays"] == ["Bajamar", "Lisboa", "Faros apagados"], phone.now()["plays"])
    phone.do("like", at="2027-01-02T00:00:00Z")
    liked = lambda: songs_of(api)["Lisboa"].get("starred")  # noqa: E731
    check("the heart reaches the server", wait(liked, 5, 0.2))
    check("sleep at the end of the song", phone.do("sleep", minutes=None)["sleep"]["atEnd"])
    phone.do("seek", fraction=0.95)
    check("stops there", wait(lambda: not phone.now()["playing"] and phone.now()["title"] == "Faros apagados", 10, 0.2), phone.now())

    phone.press('//*[@id="mini-player"]')
    time.sleep(1.5)
    phone.picture("4-player")
    phone.do("toggle")
    phone.do("seek", fraction=0.5)
    check("it sounds again", phone.sounds("Faros apagados"))
    time.sleep(2)
    before = phone.now()
    phone.quit()
    phone.open()
    check("closed by the system, it comes back to the same song", wait(lambda: phone.now()["title"] == "Faros apagados", 15, 0.3), phone.now())
    after = phone.now()
    check("in the same place, and silent", not after["playing"] and abs(after["position"] - before["position"]) < 4_000, [before["position"], after["position"]])
    check("with its queue", after["plays"] == before["plays"], after["plays"])
    phone.do("toggle")
    check("and it goes on", phone.sounds("Faros apagados") and phone.now()["position"] >= after["position"], phone.now())
    phone.do("close")
    check("closing the player empties it", phone.now()["titles"] == [])
    phone.do("play", tracks=[songs["Lisboa"]], index=0)
    check("one alone", phone.sounds("Lisboa"))
    count = lambda: api.get("/api/listening/summary", params={"days": 7}).json().get("count", 0)  # noqa: E731
    heard = count()
    check("what was heard is in the history", wait(lambda: count() >= 1, 40, 1), [heard, count()])


def away(report: Report, desk: Desk, base: str, api: httpx.Client, serve) -> None:
    """Without the server, and with one that refuses a song."""
    check, phone, songs = report.check, Phone(desk), songs_of(api)
    if not check("it opens the library", signed(phone, base)):
        return
    states = lambda: {t: phone.order("downloads_state")["songs"].get(s["id"]) for t, s in songs.items()}  # noqa: E731
    phone.phone_says(type="network", online=True, metered=True)
    phone.named("Biblioteca")
    phone.named("Playlists")
    phone.touch("Para el viaje")
    wait(lambda: phone.sees("Faros apagados"), 8, 0.2)
    phone.named("Descargar playlist")
    check("with mobile data it waits for Wi-Fi", wait(lambda: phone.order("downloads_state")["problem"] == "wifi", 5, 0.2), states())
    check("and says so", wait(lambda: phone.sees("cuando haya Wi‑Fi"), 5, 0.2))
    phone.phone_says(type="network", online=True, metered=False)
    check("with Wi-Fi the list arrives", wait(lambda: set(states().values()) == {"done"}, 25, 0.3), states())
    phone.picture("5-downloaded")
    key = phone.order("downloads_state")["rows"][0]["key"]
    phone.order("downloads_remove", key=key)
    for title in ("Bajamar", "Faros apagados"):
        phone.order("downloads_keep", chosen={"kind": "song", "id": songs[title]["id"], "title": title, "songs": [songs[title]]})
    check("single songs too", wait(lambda: states() == {"Bajamar": "done", "Faros apagados": "done", "Lisboa": None, "Último tren": None}, 15, 0.3), states())

    everything = [songs[t] for t in TITLES]
    phone.do("play", tracks=everything, index=1)
    check("one of the server sounds", phone.sounds("Lisboa"))
    serve(False)
    phone.do("seek", fraction=0.6)
    check("without the server it says that it tries again", wait(lambda: phone.now()["error"] == "reconnecting" or phone.sees("Reintentando"), 20, 0.1), phone.now())
    at = phone.now()["position"]
    serve(True)
    check("and goes on from the same second when it is back", phone.sounds("Lisboa", 20) and phone.now()["position"] >= at, [at, phone.now()])
    serve(False)
    phone.do("play", tracks=everything, index=0)
    check("what is on the phone sounds without the server", phone.sounds("Bajamar", 10), phone.now())
    phone.do("seek", fraction=0.95)
    check("and it skips what is not", phone.sounds("Faros apagados", 40), phone.now())
    phone.picture("6-away")
    phone.quit()
    phone.open()
    check("without the server it opens", wait(lambda: phone.js("return !!document.querySelector('nav')"), 15, 0.2))
    phone.named("Biblioteca")
    check("with the library it knew", wait(lambda: phone.sees("Para el viaje"), 10, 0.3))
    phone.do("toggle")
    check("and plays", phone.sounds("Faros apagados", 15), phone.now())
    time.sleep(SECONDS - 5)
    serve(True)
    count = lambda: api.get("/api/listening/summary", params={"days": 7}).json().get("count", 0)  # noqa: E731
    check("what was heard meanwhile arrives later", wait(lambda: count() >= 1, 60, 1), count())

    gone = {"id": "youtube|vTIdWdPEe2M", "title": "Ya no está", "artist": "Nadie", "duration": 60,
            "_musicTrack": {"source": "youtube", "source_id": "vTIdWdPEe2M", "title": "Ya no está", "artist": "Nadie", "album": "", "duration": 60}}
    phone.do("play", tracks=[gone, songs["Lisboa"]], index=0)
    check("a song that is gone is skipped", phone.sounds("Lisboa", 15), phone.now())


def people(report: Report, desk: Desk, base: str, api: httpx.Client, serve) -> None:
    """Two people on the same phone: nothing of one is seen by the other."""
    check, phone, songs = report.check, Phone(desk), songs_of(api)
    api.post("/api/admin/accounts", json={"username": "bea", "password": "bea-lab-password"}).raise_for_status()
    if not check("it opens the library", signed(phone, base)):
        return
    phone.do("play", tracks=[songs[t] for t in TITLES], index=0)
    check("a song sounds", phone.sounds("Bajamar"))
    phone.order("downloads_keep", chosen={"kind": "song", "id": songs["Lisboa"]["id"], "title": "Lisboa", "songs": [songs["Lisboa"]]})
    wait(lambda: phone.order("downloads_state")["songs"].get(songs["Lisboa"]["id"]) == "done", 15, 0.3)
    home = desk.home / ".local/share/io.github.davalonie.requiem.phone"
    config = desk.home / ".config/io.github.davalonie.requiem.phone/session.json"
    check("the session is only for this person", config.stat().st_mode & 0o777 == 0o600)
    phone.named("Más")
    phone.picture("7-more")
    phone.touch("Ajustes y cuenta")
    time.sleep(1)
    phone.picture("8-settings")
    check("the settings are the iPhone's", phone.sees("Ahorro de datos") and not phone.sees("Android Auto"))
    phone.named("Cerrar sesión")
    phone.press('//dialog[@open]//button[contains(@class, "yes")]')
    check("signing out comes back to the start", wait(lambda: phone.js("return !document.querySelector('nav') && !!document.querySelector('input[type=password]')"), 15, 0.2))
    check("the session is gone", not config.exists())
    check("and the queue", wait(lambda: not list(home.glob("player/queue-*.json")), 5, 0.2))
    phone.sign_in(base, "bea", "bea-lab-password")
    check("somebody else comes in", wait(lambda: phone.js("return !!document.querySelector('nav')"), 15, 0.2))
    check("with no song", phone.now()["titles"] == [])
    check("nor downloads", phone.order("downloads_state")["rows"] == [])
    phone.quit()
    phone.open()
    check("and comes back to hers", wait(lambda: phone.js("return !!document.querySelector('nav')"), 15, 0.2) and phone.order("who")["username"] == "bea")
    api.post("/api/admin/accounts/bea/disable").raise_for_status()
    phone.named("Biblioteca")
    check("when the server ends the session, it asks to sign in", wait(lambda: phone.js("return !document.querySelector('nav')"), 15, 0.2)
          and not config.exists())


def main(argv: list[str]) -> int:
    server_binary, app = (Path(a).resolve() for a in argv[:2])
    pictures = Path(argv[2] if len(argv) > 2 else ROOT / "runtime/app-linux/phone").resolve()
    pictures.mkdir(parents=True, exist_ok=True)
    parts = [part for part in (use, away, people) if len(argv) < 4 or part.__name__ == argv[3]]
    with ThreadPoolExecutor() as pool:
        reports = list(pool.map(lambda part: lab(part, server_binary, app, pictures), parts))
    print(json.dumps({"checks": [c for r in reports for c in r.checks],
                      "measures": {k: v for r in reports for k, v in r.measures.items()}}, indent=1, ensure_ascii=False))
    return 1 if not reports or any(r.failed for r in reports) else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

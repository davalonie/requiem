"""The installed app of Windows and macOS (#66) as a person uses it, against the real server and a real Navidrome 0.66.0.

    python installed_app_lab.py windows SETUP.exe PICTURES     on Windows, with the server inside WSL
    python installed_app_lab.py macos Requiem.dmg PICTURES     on a Mac, with the server beside it: a shorter walk
    python installed_app_lab.py serve                          what it starts there: see `Served`

It installs the package for this person, as they would, and uses it: sign in, play, the media controls of the system, close
and open again, quit and come back, download and play without the server, and uninstall. The page is driven through the
debugging port that WebView2 opens when it is asked to from outside, and the media controls through the same interface as the
keyboard and the panel of Windows. On a Mac, what is pressed is what a screen reader would. The sound goes to nowhere (REQUIEM_SILENT): a computer of GitHub has no sound device.

`serve` needs REQUIEM_SERVER (the built server) and NAVIDROME_BINARY. Everything is temporary and fictitious. Prints a JSON
report and exits non-zero when a check fails. Meant for app-build.yml and app-macos.yml: it installs and uninstalls Requiem.
"""
from __future__ import annotations

import asyncio
import contextlib
import http.server
import json
import os
import re
import subprocess
import sys
import threading
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PASSWORD = "ana-lab-password"
LIST = "Para el viaje"
SECONDS = 40
TITLES = ["Bajamar", "Lisboa", "Faros apagados", "Último tren"]


# ---- The server, where it can run.

def serve() -> int:
    """Says where it listens in one line of JSON, and stops when its input ends."""
    from desktop_app_lab import SONGS, seed
    from library_lab import wait
    from real_stack import Stack
    assert [s[0] for s in SONGS] == TITLES
    with Stack({}, binary=Path(os.environ["REQUIEM_SERVER"])) as stack:
        stack.people("ana")
        seed(stack.music / stack.call("ana", "GET", "/api/me").json()["userId"])

        def indexed() -> bool:
            # Navidrome may still be at the scan it starts with, which did not see them, and refuses another meanwhile.
            stack.call("ana", "POST", "/api/rescan").raise_for_status()
            return wait(lambda: len(stack.songs("ana")) == len(SONGS), 5)

        if not wait(indexed, 60):
            raise RuntimeError("the songs were not indexed: " + stack.navidrome_log()[-2000:])
        ids = {s["title"]: s["id"] for s in stack.songs("ana")}
        stack.call("ana", "GET", "/api/library/createPlaylist", params={"name": LIST, "songId": [ids[t] for t in TITLES]}).raise_for_status()

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                what, answer = self.path.strip("/"), ""
                if what == "off":
                    stack.stop_server()
                elif what == "on":
                    stack.start_server()
                elif what == "log":
                    answer = (stack.temp / "server.log").read_text()
                elif what == "heard":
                    answer = stack.call("ana", "GET", "/api/listening/summary", params={"period": "week"}).text
                data = answer.encode()
                self.send_response(200)
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        control = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=control.serve_forever, daemon=True).start()
        print(json.dumps({"server": stack.port, "control": control.server_port}), flush=True)
        sys.stdin.read()
    return 0


class Served:
    """`serve` in another process: inside WSL on Windows, which does not run the server."""

    def __init__(self, command: list[str]):
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        line = self.process.stdout.readline()
        if not line:
            raise RuntimeError("the server did not start")
        where = json.loads(line)
        self.base, self.control = (f"http://localhost:{where[name]}" for name in ("server", "control"))

    def ask(self, what: str) -> str:
        with urllib.request.urlopen(f"{self.control}/{what}", timeout=60) as answer:
            return answer.read().decode()

    def stop(self) -> None:
        self.process.stdin.close()
        self.process.wait(40)


class Report:
    def __init__(self):
        self.checks, self.measures = [], {}

    def check(self, name: str, ok, detail=None) -> bool:
        self.checks.append({"check": name, "ok": bool(ok), **({} if detail is None else {"detail": detail})})
        print("ok  " if ok else "FAIL", name, "" if ok else detail, file=sys.stderr, flush=True)
        return bool(ok)


def wait(predicate, seconds=10.0, step=0.1) -> bool:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        with contextlib.suppress(OSError):
            if predicate():
                return True
        time.sleep(step)
    return False


# ---- The app on Windows.

class Windows:
    PORT = 9333
    EXE = "requiem-app.exe"

    def __init__(self, pictures: Path):
        from playwright.sync_api import sync_playwright
        self.pictures = pictures
        self.home = Path(os.environ["LOCALAPPDATA"]) / "Requiem"
        self.play = sync_playwright().start()
        self.browser = self.page = None
        self.thread = ThreadPoolExecutor(1)  # Playwright has its own loop in this one.

    def install(self, setup: Path) -> None:
        subprocess.run([str(setup), "/S"], check=True, timeout=300)

    def uninstall(self) -> None:
        subprocess.run([str(self.home / "uninstall.exe"), "/S"], check=True, timeout=120)

    def debuggable(self) -> None:
        """WebView2 reads this beside what the app asks for. Its variable of the environment is not heard by an app that runs as
        administrator, like everything in a computer of GitHub."""
        import winreg
        key = r"SOFTWARE\Policies\Microsoft\Edge\WebView2\AdditionalBrowserArguments"
        with winreg.CreateKeyEx(winreg.HKEY_LOCAL_MACHINE, key) as made:
            winreg.SetValueEx(made, self.EXE, 0, winreg.REG_SZ, f"--remote-debugging-port={self.PORT}")

    def open(self) -> None:
        env = {**os.environ, "REQUIEM_SILENT": "1"}
        with open(self.pictures / "app.log", "ab") as log:
            subprocess.Popen([str(self.home / self.EXE)], env=env, stdout=log, stderr=log)

    def attach(self) -> None:
        """The page of an app that has just opened."""
        why = None

        def found():
            nonlocal why
            try:
                self.browser = self.play.chromium.connect_over_cdp(f"http://127.0.0.1:{self.PORT}")
            except Exception as error:  # noqa: BLE001 - not listening yet
                why = error
                return False
            pages = [p for c in self.browser.contexts for p in c.pages if "requiem" in p.url]
            self.page = pages[0] if pages else None
            return self.page is not None
        if not wait(found, 40, 0.5):
            views = subprocess.run(["powershell", "-Command", "(Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\").CommandLine"],
                                   capture_output=True, text=True).stdout
            raise RuntimeError(f"its page was not found: {why}\n{views[:1500]}")
        self.page.set_default_timeout(15_000)

    def alive(self) -> int:
        listed = subprocess.run(["tasklist", "/FI", f"IMAGENAME eq {self.EXE}", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout
        return listed.count(self.EXE)

    def windows(self) -> list[int]:
        """Those that are seen."""
        import ctypes
        from ctypes import wintypes
        user, found = ctypes.windll.user32, []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def one(window, _):
            text = ctypes.create_unicode_buffer(64)
            user.GetWindowTextW(window, text, 64)
            if text.value == "Requiem" and user.IsWindowVisible(window):
                found.append(window)
            return True
        user.EnumWindows(one, 0)
        return found

    def close(self) -> None:
        """What the button of the title bar sends."""
        import ctypes
        for window in self.windows():
            ctypes.windll.user32.PostMessageW(window, 0x0010, 0, 0)

    def quit(self) -> None:
        self.page.keyboard.press("Control+q")

    def picture(self, name: str) -> None:
        with contextlib.suppress(Exception):
            self.page.screenshot(path=self.pictures / f"{name}.png")
        with contextlib.suppress(Exception):
            from PIL import ImageGrab
            ImageGrab.grab().save(self.pictures / f"{name}-screen.png")

    async def session(self):
        from winrt.windows.media.control import GlobalSystemMediaTransportControlsSessionManager as Manager
        manager = await Manager.request_async()
        for session in manager.get_sessions():
            if "requiem" in session.source_app_user_model_id.lower():
                return session
        return None

    def now(self) -> dict:
        """What the media controls of Windows show."""
        async def read():
            session = await self.session()
            if session is None:
                return {"status": None, "title": None, "at": 0.0}
            song, line = await session.try_get_media_properties_async(), session.get_timeline_properties()
            status = session.get_playback_info().playback_status
            return {"app": session.source_app_user_model_id, "status": {4: "playing", 5: "paused"}.get(int(status), int(status)), "title": song.title,
                    "artist": song.artist, "album": song.album_title, "cover": song.thumbnail is not None,
                    "at": line.position.total_seconds(), "length": line.end_time.total_seconds()}
        return self.thread.submit(asyncio.run, read()).result(20)

    def press(self, key: str) -> None:
        async def ask():
            session = await self.session()
            if session is None:
                return
            if key.startswith("to "):
                await session.try_change_playback_position_async(int(float(key[3:]) * 10_000_000))
            else:
                await getattr(session, {"play": "try_play_async", "pause": "try_pause_async", "next": "try_skip_next_async"}[key])()
        self.thread.submit(asyncio.run, ask()).result(20)


def either(spanish: str, english: str) -> re.Pattern:
    return re.compile(f"^({spanish}|{english})$")


def use(report: Report, app: Windows, served: Served) -> None:
    check = report.check
    playing = lambda title, seconds=12: wait(lambda: (n := app.now())["status"] == "playing" and n["title"] == title and n["at"] > 0, seconds, 0.3)  # noqa: E731
    files = lambda: {p.relative_to(app.home).as_posix() for p in app.home.rglob("*") if p.is_file()}  # noqa: E731
    check("it is installed whole, without an administrator", {"requiem-app.exe", "libmpv-2.dll", "licenses/libmpv.txt", "licenses/LGPL-2.1.txt",
                                                               "licenses/Requiem.txt", "uninstall.exe"} <= files(), sorted(files()))
    began = time.monotonic()
    app.open()
    if not check("it opens", wait(lambda: len(app.windows()) == 1, 40)):
        return
    report.measures["windowSeconds"] = round(time.monotonic() - began, 1)
    app.attach()
    page = app.page
    page.locator("form input").nth(2).wait_for()
    app.picture("1-login")

    def sign_in(password: str) -> None:
        for n, text in enumerate((served.base, "ana", password)):
            page.locator("form input").nth(n).fill(text)
        page.locator("form button[type=submit]").click()

    sign_in("not-her-password")
    page.get_by_text(re.compile("Usuario o contraseña incorrectos|Wrong user name or password")).wait_for()
    sign_in(PASSWORD)
    library = page.get_by_role("button", name=either("Biblioteca", "Library")).first
    check("it signs in", wait(lambda: library.is_visible(), 20))
    time.sleep(2)
    app.picture("2-home")

    library.click()
    page.get_by_role("button", name=re.compile(f"(Abrir|Open) {LIST}")).click()
    covers = lambda: page.evaluate("[...document.images].filter(i => i.complete && i.naturalWidth > 1).length")  # noqa: E731
    check("the covers of the server are seen", wait(lambda: covers() > 0, 10), covers())
    pressed = time.monotonic()
    page.locator("button:visible", has_text=re.compile(r"^\W*(Reproducir|Play)\s*$")).first.click()
    check("it plays, and the system says what", playing(TITLES[0], 20), app.now())
    report.measures["playSeconds"] = round(time.monotonic() - pressed, 1)
    check("with its artist, album, cover and length", wait(lambda: (n := app.now())["cover"] and abs(n["length"] - SECONDS) < 1 and n["artist"] == "Lúa Norte"
                                                         and n["album"] == "Mareas", 8, 0.3), app.now())
    app.picture("3-playing")

    app.press("pause")
    check("the Pause key pauses", wait(lambda: app.now()["status"] == "paused", 5), app.now())
    held = app.now()["at"]
    time.sleep(2)
    check("and it stays there", app.now()["at"] == held, [held, app.now()["at"]])
    app.press("play")
    check("the Play key goes on", wait(lambda: app.now()["status"] == "playing", 5), app.now())
    app.press("next")
    check("the Next key passes one song", playing(TITLES[1]), app.now())
    app.press(f"to {SECONDS - 6}")
    check("the bar of the system moves the song", wait(lambda: SECONDS - 7 <= app.now()["at"] < SECONDS, 6), app.now())
    check("the next song follows by itself", playing(TITLES[2], 15), app.now())

    app.close()
    check("closing hides the window", wait(lambda: not app.windows(), 6) and app.alive() == 1, [app.windows(), app.alive()])
    time.sleep(20)  # Half a song is a listen.
    app.press(f"to {SECONDS - 5}")
    check("the music goes on without a window", playing(TITLES[3], 15), app.now())
    app.open()
    check("opening it again shows the same one", wait(lambda: len(app.windows()) == 1, 15) and app.alive() == 1 and app.now()["title"] == TITLES[3],
          [app.windows(), app.alive(), app.now()])
    heard = json.loads(served.ask("heard"))
    check("what was heard is in the history", heard["count"] >= 1, heard["count"])
    app.press("pause")
    wait(lambda: app.now()["status"] == "paused", 5)
    time.sleep(1.5)
    app.close()
    wait(lambda: not app.windows(), 6)
    time.sleep(5)
    check("closing in silence leaves it in the tray", app.alive() == 1 and not app.windows())
    app.picture("4-tray")
    app.open()
    wait(lambda: len(app.windows()) == 1, 15)

    # Downloaded, and then without the server.
    page.get_by_role("button", name=either("Descargar", "Download")).first.click()
    folder = Path(os.environ["APPDATA"]) / "io.github.davalonie.requiem/downloads"
    whole = lambda: len(list(folder.glob("*/*.flac")))  # noqa: E731
    check("the playlist is downloaded", wait(lambda: whole() == len(TITLES), 40, 0.3), [str(p) for p in folder.rglob("*")][:20])
    time.sleep(2)
    app.picture("5-downloaded")
    before = app.now()
    app.quit()
    check("Ctrl+Q leaves", wait(lambda: app.alive() == 0, 10))
    app.open()
    app.attach()
    page = app.page
    library = page.get_by_role("button", name=either("Biblioteca", "Library")).first
    check("it remembers the session, kept by Windows", wait(lambda: library.is_visible(), 20))
    check("and not in a file", not list((Path(os.environ["APPDATA"]) / "io.github.davalonie.requiem").glob("session*")))
    check("the song and the second", wait(lambda: app.now()["title"] == before["title"], 10), [before, app.now()])
    app.press("play")
    check("and goes on from there", wait(lambda: (n := app.now())["status"] == "playing" and before["at"] - 1 <= n["at"] <= before["at"] + 6, 10), [before, app.now()])
    app.press("pause")
    app.picture("6-restarted")

    served.ask("off")
    app.quit()
    wait(lambda: app.alive() == 0, 10)
    app.open()
    app.attach()
    page = app.page
    page.get_by_text(re.compile("Sin conexión con tu servidor|No connection to your server")).wait_for(timeout=30_000)
    page.get_by_role("button", name=either("Biblioteca", "Library")).first.click()
    page.get_by_role("button", name=re.compile(f"(Abrir|Open) {LIST}")).click()
    page.locator("button:visible", has_text=re.compile(r"^\W*(Reproducir|Play)\s*$")).first.click()
    check("without the server the downloaded list plays", playing(TITLES[0]), app.now())
    app.press("next")
    check("and its next song", playing(TITLES[1]), app.now())
    app.picture("7-away")
    app.press("pause")
    served.ask("on")
    check("the server comes back", wait(lambda: page.get_by_text(re.compile("Sin conexión con tu servidor|No connection to your server")).count() == 0, 20))

    page.get_by_role("button", name=either("Más", "More")).first.click()
    page.get_by_role("button", name=re.compile("Ajustes|Settings")).first.click()
    page.get_by_role("button", name=either("Cerrar sesión", "Sign out")).first.click()
    app.picture("8-sign-out")
    page.locator("dialog[open] .yes").click()
    check("it signs out", wait(lambda: page.locator("form input").count() == 3, 15))
    app.quit()
    wait(lambda: app.alive() == 0, 10)
    app.uninstall()
    check("uninstalling takes it away", wait(lambda: not (app.home / "requiem-app.exe").exists() and not (app.home / "libmpv-2.dll").exists(), 30), sorted(files()))


# ---- The app on a Mac.

class Mac:
    """Presses through the accessibility of macOS, which GitHub allows to what its computers run."""
    APP = Path("/Applications/Requiem.app")
    DATA = Path.home() / "Library/Application Support/io.github.davalonie.requiem"
    PLAY, NEXT = 16, 17  # The keys of the keyboard, NX_KEYTYPE_PLAY and NX_KEYTYPE_NEXT.

    def __init__(self, pictures: Path):
        self.pictures = pictures

    def install(self, image: Path) -> None:
        place = subprocess.run(["hdiutil", "attach", "-nobrowse", "-readonly", str(image)], check=True, capture_output=True, text=True).stdout
        volume = place.strip().splitlines()[-1].split("\t")[-1]
        subprocess.run(["ditto", f"{volume}/Requiem.app", str(self.APP)], check=True)
        subprocess.run(["hdiutil", "detach", volume], check=True, stdout=subprocess.DEVNULL)

    def pid(self) -> int | None:
        found = subprocess.run(["pgrep", "-f", str(self.APP)], capture_output=True, text=True).stdout.split()
        return int(found[0]) if found else None

    def open(self) -> None:
        subprocess.run(["open", "--env", "REQUIEM_SILENT=1", str(self.APP)], check=True)

    def picture(self, name: str) -> None:
        subprocess.run(["screencapture", "-x", str(self.pictures / f"{name}.png")], check=False)

    @staticmethod
    def read(element, name: str):
        import ApplicationServices as AX
        return AX.AXUIElementCopyAttributeValue(element, name, None)[1]

    def elements(self):
        """What the windows of the app have, each thing after what holds it."""
        import ApplicationServices as AX
        if (pid := self.pid()) is None:
            return
        left = list(reversed(self.read(AX.AXUIElementCreateApplication(pid), "AXWindows") or []))
        while left:
            one = left.pop()
            yield one
            left.extend(reversed(self.read(one, "AXChildren") or []))

    def says(self, element) -> str:
        return " ".join(str(v) for name in ("AXTitle", "AXDescription", "AXValue") if (v := self.read(element, name)))

    def windows(self) -> int:
        return sum(self.read(e, "AXRole") == "AXWindow" for e in self.elements())

    def sees(self, *texts: str, seconds: float = 15) -> bool:
        return wait(lambda: any(t in self.says(e) for e in self.elements() for t in texts), seconds, 0.3)

    def press(self, *names: str, seconds: float = 15) -> None:
        import ApplicationServices as AX

        def done() -> bool:
            for e in self.elements():
                if self.read(e, "AXRole") in ("AXButton", "AXLink") and self.says(e).strip() in names:
                    return AX.AXUIElementPerformAction(e, "AXPress") == 0
            return False
        if not wait(done, seconds, 0.3):
            self.picture("nothing-to-press")
            (self.pictures / "nothing-to-press.txt").write_text("\n".join(f"{self.read(e, 'AXRole')} {self.says(e)}" for e in self.elements()))
            raise RuntimeError(f"nothing to press: {names}")

    def type(self, place: int, text: str) -> None:
        import ApplicationServices as AX
        import Quartz
        field = [e for e in self.elements() if self.read(e, "AXRole") == "AXTextField"][place]
        AX.AXUIElementSetAttributeValue(field, "AXFocused", True)
        time.sleep(0.3)
        for key, flags, letters in [(0, Quartz.kCGEventFlagMaskCommand, "a"), *((0, 0, c) for c in text)]:
            for down in (True, False):
                event = Quartz.CGEventCreateKeyboardEvent(None, key, down)
                Quartz.CGEventSetFlags(event, flags)
                if not flags:
                    Quartz.CGEventKeyboardSetUnicodeString(event, len(letters), letters)
                Quartz.CGEventPostToPid(self.pid(), event)
            time.sleep(0.01)

    def key(self, key: int) -> None:
        import AppKit
        import Quartz
        for state in (0xA, 0xB):
            event = AppKit.NSEvent.otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2_(
                AppKit.NSEventTypeSystemDefined, (0, 0), state << 8, 0, 0, None, 8, key << 16 | state << 8, -1)
            Quartz.CGEventPost(Quartz.kCGHIDEventTap, event.CGEvent())


def use_mac(report: Report, app: Mac, served: Served) -> None:
    import ApplicationServices as AX
    check = report.check
    check("its signature is whole", subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app.APP)]).returncode == 0)
    if not check("this computer lets the lab press", AX.AXIsProcessTrusted()):
        return
    began = time.monotonic()
    app.open()
    if not check("it opens", wait(lambda: app.windows() == 1, 40)):
        return
    report.measures["windowSeconds"] = round(time.monotonic() - began, 1)
    check("and asks for an account", app.sees("Entrar", "Sign in"))
    app.picture("1-login")
    for n, text in enumerate((served.base, "ana", PASSWORD)):
        app.type(n, text)
    app.press("Entrar", "Sign in")
    check("it signs in", app.sees("Biblioteca", "Library", seconds=30))
    time.sleep(3)
    app.picture("2-home")
    app.press("Biblioteca", "Library")
    app.press(f"Abrir {LIST}", f"Open {LIST}")
    app.press("Reproducir", "Play")
    sounding = ("Pausar", "Pause")
    check("it plays", app.sees(*sounding, seconds=20))
    app.picture("3-playing")
    heard = lambda: json.loads(served.ask("heard"))["count"]  # noqa: E731
    check("for real: half a song later it is in the history", wait(lambda: heard() >= 1, SECONDS + 20, 2), heard())
    app.key(app.PLAY)
    check("the Play key of the keyboard pauses", app.sees("Reproducir audio", "Play audio", seconds=8))
    app.key(app.PLAY)
    app.press("Descargar", "Download")
    whole = lambda: len(list(app.DATA.glob("downloads/*/*.flac")))  # noqa: E731
    check("the playlist is downloaded", wait(lambda: whole() == len(TITLES), 40, 0.3), [str(p) for p in app.DATA.rglob("*")][:20])
    check("the session is in the keychain, and not in a file", not list(app.DATA.glob("session*")))
    subprocess.run(["pkill", "-f", str(app.APP)], check=False)
    wait(lambda: app.pid() is None, 10)
    served.ask("off")
    app.open()
    check("without the server it opens", app.sees("Sin conexión con tu servidor", "No connection to your server", seconds=40))
    app.press("Biblioteca", "Library")
    app.press(f"Abrir {LIST}", f"Open {LIST}")
    app.press("Reproducir", "Play")
    check("and what was downloaded plays", app.sees(*sounding, seconds=15))
    app.picture("4-away")
    served.ask("on")


def main(argv: list[str]) -> int:
    if argv == ["serve"]:
        return serve()
    if len(argv) != 3 or argv[0] not in ("windows", "macos"):
        print(__doc__, file=sys.stderr)
        return 2
    pictures = Path(argv[2]).resolve()
    pictures.mkdir(parents=True, exist_ok=True)
    report, served, app = Report(), None, None
    try:
        served = Served(json.loads(os.environ["REQUIEM_LAB_SERVE"]))
        if argv[0] == "macos":
            app = Mac(pictures)
            app.install(Path(argv[1]).resolve())
            use_mac(report, app, served)
        else:
            app = Windows(pictures)
            app.debuggable()
            app.install(Path(argv[1]).resolve())
            use(report, app, served)
    except Exception as error:  # noqa: BLE001 - a crash is a failed run, with what passed before it
        report.check("the lab ran to the end", False, f"{type(error).__name__}: {error}"[:2000])
    finally:
        if app is not None:
            app.picture("9-last")
            stop = ["pkill", "-f", str(app.APP)] if isinstance(app, Mac) else ["taskkill", "/F", "/IM", app.EXE]
            subprocess.run(stop, capture_output=True)
        if served is not None:
            with contextlib.suppress(Exception):
                (pictures / "server.log").write_text(served.ask("log"), encoding="utf-8")
                served.stop()
    print(json.dumps({"checks": report.checks, "measures": report.measures}, indent=1, ensure_ascii=False))
    return 1 if any(not c["ok"] for c in report.checks) or not report.checks else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    raise SystemExit(main(sys.argv[1:]))

"""The computer app (#66) as a person uses it, against the real server and a real Navidrome 0.66.0.

    python tools/lab/desktop_app_lab.py path/to/requiem-server path/to/app [pictures folder [use | gone_and_saved | tray_and_menu]]

The app (the binary, or the AppImage) opens on a virtual screen in the container of tools/app/linux.sh, without a sound
device. xdotool types and presses; playerctl, which reads what the system's own player shows, says what is playing.
Everything is temporary and fictitious and listens on 127.0.0.1 only. Prints a JSON report and exits non-zero when a
check fails. DESK_IMAGE is another container for the app: one without its libraries says whether a package is whole.
"""
from __future__ import annotations

import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import httpx
from library_lab import IMAGE, LABEL, ROOT, Report, free_port, wait

SONGS = [("Bajamar", "Lúa Norte", "Mareas", 220), ("Lisboa", "Vera Solano", "Postales", 330),
         ("Faros apagados", "Faro Sur", "Litoral", 440), ("Último tren", "Telmo Arce", "Andenes", 550)]
SECONDS = 40
# What the button of the title bar sends. There is no window manager here to have one.
CLOSE = """
import ctypes, sys
x = ctypes.CDLL("libX11.so.6"); x.XOpenDisplay.restype = ctypes.c_void_p
x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]; x.XInternAtom.restype = ctypes.c_ulong
d = x.XOpenDisplay(None); w = int(sys.argv[1])
event = (ctypes.c_long * 24)(33, 0, 1, d, w, x.XInternAtom(d, b"WM_PROTOCOLS", 0), 32, x.XInternAtom(d, b"WM_DELETE_WINDOW", 0), 0)
x.XSendEvent(ctypes.c_void_p(d), ctypes.c_ulong(w), 0, ctypes.c_long(0), ctypes.byref(event)); x.XFlush(ctypes.c_void_p(d))
"""
# A tray of the desktop: the service that says there is one, and takes the icons that register with it.
TRAY = r"""
import ctypes
d = ctypes.CDLL("libdbus-1.so.3"); new = lambda: ctypes.create_string_buffer(256); ref = ctypes.byref
for name in ("dbus_bus_get", "dbus_connection_pop_message", "dbus_message_new_method_return"): getattr(d, name).restype = ctypes.c_void_p
d.dbus_message_get_member.restype = ctypes.c_char_p
def yes(at):
    value = new(); d.dbus_message_iter_open_container(at, ord("v"), b"b", value)
    d.dbus_message_iter_append_basic(value, ord("b"), ref(ctypes.c_int(1))); d.dbus_message_iter_close_container(at, value)
bus = ctypes.c_void_p(d.dbus_bus_get(0, None)); d.dbus_bus_request_name(bus, b"org.kde.StatusNotifierWatcher", 0, None)
while d.dbus_connection_read_write(bus, -1):
    while message := d.dbus_connection_pop_message(bus):
        message = ctypes.c_void_p(message)
        if d.dbus_message_get_type(message) != 1: continue
        answer, at = ctypes.c_void_p(d.dbus_message_new_method_return(message)), new(); d.dbus_message_iter_init_append(answer, at)
        member = d.dbus_message_get_member(message)
        if member == b"Get": yes(at)
        if member == b"GetAll":
            rows, row = new(), new(); d.dbus_message_iter_open_container(at, ord("a"), b"{sv}", rows)
            d.dbus_message_iter_open_container(rows, ord("e"), None, row)
            d.dbus_message_iter_append_basic(row, ord("s"), ref(ctypes.c_char_p(b"IsStatusNotifierHostRegistered"))); yes(row)
            d.dbus_message_iter_close_container(rows, row); d.dbus_message_iter_close_container(at, rows)
        d.dbus_connection_send(bus, answer, None)
"""
PASSWORD = "ana-lab-password"
ENV = {**os.environ, "PODMAN_USERNS": os.environ.get("PODMAN_USERNS", "keep-id")}


def seed(folder: Path) -> None:
    for n, (title, artist, album, tone) in enumerate(SONGS):
        place = folder / artist / album
        place.mkdir(parents=True)
        cover = place / "cover.jpg"
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                        f"color=c={['teal', 'orange', 'purple', 'crimson'][n % 4]}:s=600x600", "-frames:v", "1", str(cover)], check=True)
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                        # Noise hardly compresses: as heavy as a real FLAC, some 1.4 Mbit/s. A tone would hide a stall.
                        f"anoisesrc=r=44100:a=0.3:seed={tone}:d={SECONDS},aformat=s16:channel_layouts=stereo",
                        "-c:a", "flac", "-metadata", f"title={title}", "-metadata", f"artist={artist}",
                        "-metadata", f"album={album}", str(place / "01.flac")], check=True)


class Desk:
    """A container with a screen and a session bus, where the app opens and closes."""

    def __init__(self, app: Path, pictures: Path, home: Path):
        self.name, self.app, self.pictures = f"requiem-lab-desk-{secrets.token_hex(4)}", app, pictures
        self.home = home
        screen = f":{100 + secrets.randbelow(9000)}"  # The containers share the network, and with it the screens' names.
        subprocess.run(["docker", "run", "-d", "--rm", "--init", "--name", self.name, "--label", LABEL, "--network", "host",
                        "--ulimit", "core=0",  # A crash of the app would leave gigabytes in the computer of whoever tries it.
                        "--user", f"{os.getuid()}:{os.getgid()}", "-v", "/etc/passwd:/etc/passwd:ro",
                        "-v", f"{app}:{app}:ro", "-v", f"{home}:{home}", "-v", f"{pictures}:{pictures}",
                        "-e", f"HOME={home}", "-e", f"DISPLAY={screen}", "-e", "LANG=es_ES.UTF-8", "-e", "REQUIEM_SILENT=1",
                        "-e", "XDG_RUNTIME_DIR=/tmp", "-e", "DBUS_SESSION_BUS_ADDRESS=unix:path=/tmp/lab-bus",
                        "-e", "APPIMAGE_EXTRACT_AND_RUN=1", os.environ.get("DESK_IMAGE", "requiem-app-linux"), "bash", "-c",
                        "dbus-daemon --session --address=$DBUS_SESSION_BUS_ADDRESS --fork; exec Xvfb $DISPLAY -screen 0 1280x860x24"],
                       check=True, stdout=subprocess.DEVNULL, env=ENV)
        if not wait(lambda: self.run("xdotool", "getdisplaygeometry").returncode == 0, 15, 0.2):
            raise RuntimeError("no screen")

    def run(self, *args, detach=False) -> subprocess.CompletedProcess:
        return subprocess.run(["docker", "exec", *(["-d"] if detach else []), self.name, *args], capture_output=True, text=True, env=ENV)

    def open(self, package: Path | None = None) -> None:
        """`package`: where the app believes that its AppImage is."""
        self.run("bash", "-c", f"APPIMAGE='{package or self.app}' exec '{self.app}' >>{self.home}/app.log 2>&1", detach=True)

    def windows(self) -> int:
        return len(self.run("xdotool", "search", "--onlyvisible", "--name", "^Requiem$").stdout.split())

    def alive(self) -> bool:
        return self.run("bash", "-c", "grep -lsE '^requiem-app' /proc/[0-9]*/comm").stdout.strip() != ""

    def keys(self, *keys) -> None:
        self.run("xdotool", "key", "--delay", "60", *keys)

    def type(self, text) -> None:
        self.run("xdotool", "type", "--delay", "25", text)

    def click(self, x, y) -> None:
        """Counted from the corner of the window, which opens in the middle of the screen."""
        self.run("xdotool", "search", "--onlyvisible", "--name", "^Requiem$", "windowmove", "0", "0")
        self.run("xdotool", "mousemove", str(x), str(y), "click", "1")

    def picture(self, name) -> None:
        self.run("import", "-window", "root", str(self.pictures / f"{name}.png"))

    def player(self, *args) -> str:
        return self.run("playerctl", "-p", "requiem", *args).stdout.strip()

    def now(self) -> tuple[str, str, float]:
        at = self.player("position")
        return self.player("status"), self.player("metadata", "title"), float(at or 0)

    def tray(self, option: str = "") -> None:
        """A press on the icon, or on an option of its menu. There is no tray here: the order goes to the app, as a tray sends it."""
        names = self.run("dbus-send", "--session", "--print-reply", "--dest=org.freedesktop.DBus", "/",
                         "org.freedesktop.DBus.ListNames").stdout.split('"')
        for name in names:
            if name.startswith("org.kde.StatusNotifierItem") and option:
                menu = ["gdbus", "call", "--session", "--dest", name, "--object-path", "/MenuBar", "--method"]
                options = self.run(*menu, "com.canonical.dbusmenu.GetLayout", "--", "0", "-1", "@as []")
                number = re.search(r"\((\d+), \{[^{}]*'label': <'" + option + "'>", options.stdout)
                if not number:
                    raise RuntimeError(f"the tray has no «{option}»: {(options.stdout + options.stderr)[:600]}")
                self.run(*menu, "com.canonical.dbusmenu.Event", number[1], "clicked", "<int32 0>", "0")
            elif name.startswith("org.kde.StatusNotifierItem"):
                self.run("dbus-send", "--session", "--print-reply", f"--dest={name}", "/StatusNotifierItem",
                         "org.kde.StatusNotifierItem.Activate", "int32:0", "int32:0")

    def close(self) -> None:
        subprocess.run(["docker", "rm", "-f", self.name], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=ENV)


def use(report: Report, desk: Desk, base: str, api: httpx.Client, serve) -> None:
    check = report.check
    began = time.monotonic()
    desk.open()
    check("it opens", wait(lambda: desk.windows() == 1, 40, 0.2))
    if report.failed:
        return
    report.measures["windowSeconds"] = round(time.monotonic() - began, 1)
    time.sleep(4)
    desk.picture("1-login")
    # The name has the focus; the address is before it.
    desk.keys("shift+Tab", "ctrl+a")
    desk.type(base)
    desk.keys("Tab")
    desk.type("ana")
    desk.keys("Tab")
    desk.type("not-her-password")
    desk.keys("Return")
    time.sleep(3)
    desk.picture("2-wrong-password")
    desk.keys("ctrl+a")
    desk.type(PASSWORD)
    desk.keys("Return")
    time.sleep(5)
    desk.picture("3-home")

    listed = api.get("/api/library/getPlaylists").json()["subsonic-response"]["playlists"]["playlist"]
    check("the playlist is on the server", [p["name"] for p in listed] == ["Para el viaje"])
    # The places come from the pictures.
    desk.click(75, 236)
    time.sleep(2)
    desk.click(467, 393)
    time.sleep(2)
    desk.picture("4-playlist")
    folder = desk.home / ".local/share/io.github.davalonie.requiem/downloads"
    whole = lambda: len(list(folder.glob("*/*.flac")))  # noqa: E731
    desk.click(1105, 480)
    time.sleep(1)
    desk.picture("4-menu")
    desk.click(968, 312)
    check("a song is downloaded", wait(lambda: whole() == 1, 10, 0.3), whole())
    desk.click(856, 396)
    check("the playlist is downloaded", wait(lambda: whole() == len(SONGS), 20, 0.3), whole())
    time.sleep(1)
    desk.picture("4-download")
    outside = [str(f) for f in desk.home.rglob("*.flac") if folder not in f.parents]
    check("nothing is left outside the app's folder", not outside, outside)
    pressed = time.monotonic()
    desk.click(658, 396)
    check("Play sounds", wait(lambda: desk.now()[0] == "Playing" and desk.now()[2] > 0, 15, 0.1), desk.now())
    report.measures["playSeconds"] = round(time.monotonic() - pressed, 1)
    time.sleep(3)
    desk.picture("5-playing")
    status, title, at = desk.now()
    check("the system's player says what is playing", title == SONGS[0][0] and at > 2, [status, title, at])
    shown = desk.player("metadata")
    check("with its cover and its length", "mpris:artUrl" in shown and f"{SECONDS}000000" in shown, shown.splitlines())

    desk.keys("space")
    time.sleep(1)
    held = desk.now()
    time.sleep(1.5)
    check("Space pauses", held[0] == "Paused" and desk.now()[2] == held[2], [held, desk.now()])
    desk.player("play")
    time.sleep(1)
    check("the Play key goes on", desk.now()[0] == "Playing", desk.now())
    desk.player("next")
    check("the Next key passes one song", wait(lambda: desk.now()[1] == SONGS[1][0], 5, 0.2), desk.now())
    time.sleep(1)
    desk.player("position", str(SECONDS - 5))
    time.sleep(1.5)
    check("it goes to a second", SECONDS - 5 <= desk.now()[2] < SECONDS - 1, desk.now())
    check("the next song follows by itself", wait(lambda: desk.now()[:2] == ("Playing", SONGS[2][0]), 12, 0.3), desk.now())

    # Closing the window: the music goes on, and passes to the next song with nobody looking.
    window = desk.run("xdotool", "search", "--onlyvisible", "--name", "^Requiem$").stdout.split()[0]
    # The new song has hardly begun: between two of them the app must not take itself for silent, and leave.
    desk.run("python3", "-c", CLOSE, window)
    check("closing hides the window", wait(lambda: desk.windows() == 0, 5, 0.2))
    time.sleep(21)  # Half of it is a listen.
    desk.player("position", str(SECONDS - 4))
    check("the music goes on without a window", wait(lambda: desk.now()[:2] == ("Playing", SONGS[3][0]), 15, 0.3), desk.now())
    desk.tray()
    check("the tray icon shows the window", wait(lambda: desk.windows() == 1, 5, 0.2))
    desk.run("python3", "-c", CLOSE, window)
    wait(lambda: desk.windows() == 0, 5, 0.2)
    desk.open()
    check("opening it again shows the same one", wait(lambda: desk.windows() == 1, 10, 0.2) and desk.now()[1] == SONGS[3][0], desk.now())
    time.sleep(1)
    desk.picture("6-back")
    heard = api.get("/api/listening/summary", params={"period": "week"}).json()
    check("what was heard is in the history", heard["count"] >= 1, heard["count"])

    desk.player("pause")
    time.sleep(1.5)
    before = desk.now()
    desk.keys("ctrl+q")
    check("Ctrl+Q leaves", wait(lambda: not desk.alive(), 8, 0.2))
    desk.open()
    wait(lambda: desk.windows() == 1, 20, 0.2)
    time.sleep(5)
    desk.picture("7-restarted")
    after = desk.now()
    check("it remembers the session, the queue and the song", after[1] == before[1] and after[0] != "Playing", [before, after])
    desk.player("play")
    time.sleep(2.5)
    again = desk.now()
    check("and goes on from the same second", again[0] == "Playing" and before[2] - 1 <= again[2] <= before[2] + 4, [before, again])
    desk.player("pause")
    desk.keys("ctrl+f")
    time.sleep(1)
    desk.type("lisb")
    time.sleep(3)
    desk.picture("8-search")
    desk.click(390, 297)
    check("the search finds a song and plays it", wait(lambda: desk.now()[:2] == ("Playing", SONGS[1][0]), 8, 0.2), desk.now())
    kept = desk.home / ".config/io.github.davalonie.requiem/session.json"
    check("without a keyring, only the person can read the session", kept.stat().st_mode & 0o777 == 0o600)

    # The server goes away: what was downloaded plays, also in an app that opens without it.
    desk.player("pause")
    serve(False)
    desk.click(75, 236)
    time.sleep(2)
    desk.keys("ctrl+q")
    wait(lambda: not desk.alive(), 8, 0.2)
    desk.open()
    check("without the server it opens", wait(lambda: desk.windows() == 1, 20, 0.2))
    time.sleep(5)
    desk.picture("9-away")
    desk.click(467, 432)
    time.sleep(2)
    desk.picture("9-away-list")
    desk.click(658, 435)
    check("without the server the downloaded list plays",
          wait(lambda: desk.now()[:2] == ("Playing", SONGS[0][0]) and desk.now()[2] > 0, 10, 0.2), desk.now())
    desk.player("next")
    check("and its next song", wait(lambda: desk.now()[:2] == ("Playing", SONGS[1][0]) and desk.now()[2] > 0, 8, 0.2), desk.now())
    desk.click(1100, 20)
    time.sleep(2)
    desk.picture("9-kept")
    desk.player("pause")
    serve(True)
    time.sleep(7)
    desk.picture("9-back")

    # A file of this computer sent to the server.
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "color=c=red:s=400x400", "-frames:v", "1",
                    str(desk.home / "c.png")], check=True)
    desk.run("cp", str(desk.home / "c.png"), "/tmp/c.png")
    desk.click(75, 236)
    time.sleep(1)
    desk.click(336, 156)
    time.sleep(1.5)
    desk.click(1126, 399)
    time.sleep(1)
    desk.picture("9-cover-menu")
    desk.click(1003, 451)
    time.sleep(2)
    desk.keys("ctrl+l")
    desk.run("xdotool", "type", "--delay", "250", "/tmp/c.png")  # Slowly: the dialog completes what is typed.
    time.sleep(1)
    desk.picture("9-cover-file")
    desk.keys("Return")
    cover = lambda: api.get("/api/library/getPlaylists").json()["subsonic-response"]["playlists"]["playlist"][0].get("coverArt", "")  # noqa: E731
    check("a cover from this computer reaches the server", wait(lambda: cover().startswith("requiem-art-"), 10, 0.3), cover())
    time.sleep(1)
    desk.picture("9-cover")


    desk.click(75, 288)
    time.sleep(1)
    desk.click(718, 361)
    time.sleep(2)
    desk.click(718, 300)
    desk.keys("End")
    time.sleep(1.5)
    desk.picture("9-settings")
    desk.click(714, 377)
    time.sleep(1.5)
    desk.picture("10-leave")
    desk.keys("Return")
    check("signing out forgets the session", wait(lambda: not kept.exists(), 6, 0.2))
    me = api.get("/api/me").status_code
    check("and only the one of this app", me == 200, me)
    time.sleep(2)
    desk.picture("11-login-again")


def left(desk: Desk) -> bool:
    """Closes the window. Whether the app left with it."""
    window = desk.run("xdotool", "search", "--onlyvisible", "--name", "^Requiem$").stdout.split()[0]
    desk.run("python3", "-c", CLOSE, window)
    wait(lambda: desk.windows() == 0, 5, 0.2)
    return wait(lambda: not desk.alive(), 5, 0.2)


def tray_and_menu(report: Report, desk: Desk, base: str, api: httpx.Client, serve) -> None:
    """Where the app is when its window closes in silence (#100), and the AppImage in the system's menu."""
    check, opened = report.check, lambda: wait(lambda: desk.windows() == 1, 30, 0.2)  # noqa: E731
    desk.open()
    check("it opens", opened())
    time.sleep(3)
    check("without a tray, closing in silence leaves", left(desk))

    desk.run("python3", "-c", TRAY, detach=True)
    time.sleep(1)
    desk.open()
    opened()
    time.sleep(3)
    check("with a tray, closing in silence only hides it", not left(desk) and desk.windows() == 0)
    desk.tray()
    check("and its icon shows it again", wait(lambda: desk.windows() == 1, 5, 0.2))

    entry = desk.home / ".local/share/applications/Requiem.desktop"
    desk.keys("shift+Tab", "ctrl+a")
    for text in (base, "ana", PASSWORD):
        desk.type(text)
        desk.keys("Tab" if text != PASSWORD else "Return")
    time.sleep(4)
    desk.keys("ctrl+f")
    time.sleep(1)
    desk.type("lisboa")
    time.sleep(4)
    desk.click(390, 297)
    wait(lambda: desk.now()[0] == "Playing" and desk.now()[2] > 0, 10, 0.2)
    desk.player("pause")
    check("with a song paused, closing only hides it", not left(desk) and desk.windows() == 0 and desk.now()[:2] == ("Paused", "Lisboa"), desk.now())
    desk.tray("Reproducir o pausar")
    check("and the tray's menu plays", wait(lambda: desk.now()[:2] == ("Playing", "Lisboa"), 5, 0.1) and desk.windows() == 0, desk.now())
    desk.tray("Mostrar Requiem")
    check("shows it", wait(lambda: desk.windows() == 1, 5, 0.2))
    desk.tray("Salir")
    check("and leaves", wait(lambda: not desk.alive(), 8, 0.2))

    desk.open()
    opened()
    time.sleep(4)
    check("nothing is added without asking", not entry.exists())
    desk.click(75, 288)
    time.sleep(1)
    desk.click(717, 351)
    time.sleep(1.5)
    desk.run("xdotool", "mousemove", "717", "500", "click", "--repeat", "30", "--delay", "20", "5")
    time.sleep(1)
    desk.click(1038, 181)
    check("it is added when it is asked for", wait(entry.exists, 5, 0.2))
    time.sleep(1)
    desk.picture("14-settings")
    text = entry.read_text()
    check("its entry opens this file", f'\nExec="{desk.app}"\n' in text, text)
    check("and has its icon", (desk.home / ".local/share/icons/hicolor/256x256/apps/io.github.davalonie.requiem.png").stat().st_size > 1000)
    desk.keys("ctrl+q")
    wait(lambda: not desk.alive(), 8, 0.2)
    desk.open(Path("/opt/Otra versión.AppImage"))
    check("a file with another name puts it right", wait(lambda: '\nExec="/opt/Otra versión.AppImage"\n' in entry.read_text(), 20, 0.2), entry.read_text())
    opened()
    time.sleep(4)
    desk.click(75, 288)
    time.sleep(1)
    desk.click(717, 351)
    time.sleep(1.5)
    desk.run("xdotool", "mousemove", "717", "500", "click", "--repeat", "30", "--delay", "20", "5")
    time.sleep(1)
    desk.click(1038, 181)
    check("and it is taken away", wait(lambda: not entry.exists(), 5, 0.2))
    check("with its icon", not list(desk.home.glob(".local/share/icons/**/*.png")))

    left(desk)
    desk.run("pkill", "-f", "StatusNotifierWatcher")
    time.sleep(5)
    check("a tray that blinks takes nothing away", desk.alive())
    check("one that does not come back leaves no app that nobody sees", wait(lambda: not desk.alive(), 10, 0.2))


def gone_and_saved(report: Report, desk: Desk, base: str, api: httpx.Client, serve) -> None:
    """A song that YouTube no longer has, inside a list, and «Guardar en una playlist» with the server off."""
    check = report.check
    lisbon = next(s for s in api.get("/api/library/search3", params={"query": "Lisboa"}).json()["subsonic-response"]["searchResult3"]["song"])
    rows = [("youtube", "gone0000001", "Ya no está", "Nadie", 200), ("navidrome", lisbon["id"], "Lisboa", "Vera Solano", SECONDS)]
    api.post("/api/mixed-playlists", json={"name": "Con una borrada", "revision": 0, "items": [
        {"id": str(uuid.uuid4()), "track": dict(zip(("source", "source_id", "title", "artist", "duration"), row, strict=True))}
        for row in rows]}).raise_for_status()
    desk.open()
    if not wait(lambda: desk.windows() == 1, 40, 0.2):
        raise RuntimeError("the app did not open")
    time.sleep(4)
    desk.keys("shift+Tab", "ctrl+a")
    for text in (base, "ana", PASSWORD):
        desk.type(text)
        desk.keys("Tab" if text != PASSWORD else "Return")
    time.sleep(4)
    desk.click(75, 236)
    time.sleep(2)
    desk.picture("12-library")
    desk.click(467, 475)
    time.sleep(2)
    desk.picture("12-gone-list")
    log = desk.home.parent / "server.log"
    asked = lambda: log.read_text().count("kind=external")  # noqa: E731
    before, pressed = asked(), time.monotonic()
    desk.click(398, 506)
    check("a song that is gone is skipped at once", wait(lambda: desk.now()[:2] == ("Playing", "Lisboa") and desk.now()[2] > 0, 10, 0.1), desk.now())
    report.measures["goneSeconds"] = round(time.monotonic() - pressed, 1)
    time.sleep(3)  # Nobody insists meanwhile.
    lines = [line for line in log.read_text().splitlines() if "kind=external" in line][before:]
    # libmpv does not say why it failed: the app asks the server, which remembers it.
    check("YouTube is asked for it once", sum("cache=miss" in line for line in lines) == 1, lines)
    check("and the app insists no more", len(lines) == 2 and "cache=gone" in lines[1], lines)
    desk.picture("12-gone-playing")
    desk.click(658, 736)
    time.sleep(1.5)
    desk.picture("13-save")

    # With the server off: one more list and one less. It is sent when the app opens again with it.
    def has() -> tuple[bool, list[str]]:
        starred = api.get("/api/library/getStarred2").json()["subsonic-response"]["starred2"].get("song", [])
        lists = api.get("/api/library/getPlaylists").json()["subsonic-response"]["playlists"]["playlist"]
        trip = next(p["id"] for p in lists if p["name"] == "Para el viaje")
        entries = api.get("/api/library/getPlaylist", params={"id": trip}).json()["subsonic-response"]["playlist"]["entry"]
        return [s["title"] for s in starred] == ["Lisboa"], [s["title"] for s in entries]

    everything = [s[0] for s in SONGS]
    check("before, in the trip and not a favourite", has() == (False, everything), has())
    desk.player("pause")
    serve(False)
    desk.click(796, 410)
    desk.click(796, 578)
    time.sleep(1.5)
    desk.picture("13-save-away")
    desk.click(796, 198)
    time.sleep(1)
    desk.keys("ctrl+q")
    check("it closes with changes to send", wait(lambda: not desk.alive(), 8, 0.2))
    serve(True)
    check("the server does not know them yet", has() == (False, everything), has())
    desk.open()
    check("they are sent on opening it again", wait(lambda: has() == (True, [t for t in everything if t != "Lisboa"]), 30, 0.5), has())
    time.sleep(3)
    check("and only once", has() == (True, [t for t in everything if t != "Lisboa"]), has())
    desk.picture("13-saved")


def lab(part, server_binary: Path, app: Path, pictures: Path) -> Report:
    """One part with a server, a Navidrome and a screen of its own."""
    report = Report()
    temp = Path(tempfile.mkdtemp(prefix="desktop-app-lab-", dir=ROOT / "runtime"))
    music, nd_data, data, keys, web, home = (temp / n for n in ("music", "nd-data", "data", "keys", "web", "home"))
    for folder in (music, nd_data, data, keys, web, home):
        folder.mkdir(mode=0o700)
    technical = secrets.token_urlsafe(24)
    (keys / "managed").write_text("lab\n")
    (keys / "navidrome-admin.password").write_text(technical + "\n")
    container = f"requiem-lab-desktop-{secrets.token_hex(4)}"
    nd_port, app_port = free_port(), free_port()
    nd, base = f"http://127.0.0.1:{nd_port}", f"http://127.0.0.1:{app_port}"
    env = {"PATH": os.environ["PATH"], "REQUIEM_LISTEN": f"127.0.0.1:{app_port}", "REQUIEM_DATA_DIR": str(data),
           "REQUIEM_WEB_DIR": str(web), "MUSIC_DIR": str(music), "NAVIDROME_URL": nd + "/", "MUSIC_KEYS_DIR": str(keys),
           "MUSIC_COOKIE_SECURE": "false", "MUSIC_PUBLIC_ORIGIN": base, "MUSIC_FREE_SPACE_RESERVE_BYTES": "0"}
    # Songs from outside that YouTube refuses, in its own words.
    (temp / "helper.py").write_text(
        "import os, runpy, sys\n"
        f"os.environ.update(REQUIEM_HELPER_EXTRA='failing_provider', REQUIEM_FAILING_LOG={str(temp / 'extractions')!r})\n"
        f"sys.path.insert(0, {str(ROOT / 'tools/lab')!r})\n"
        f"runpy.run_path({str(ROOT / 'server/helper/requiem_helper.py')!r}, run_name='__main__')\n")
    env |= {"REQUIEM_HELPER_PYTHON": sys.executable, "REQUIEM_HELPER_SCRIPT": str(temp / "helper.py"),
            "MUSIC_YOUTUBE_CAPABILITIES": "stream", "MUSIC_EXTERNAL_PROVIDERS": "off"}
    server = desk = None
    try:
        subprocess.run(["docker", "run", "-d", "--name", container, "--label", LABEL, "--user",
                        f"{os.getuid()}:{os.getgid()}", "-p", f"127.0.0.1:{nd_port}:4533", "-v", f"{music}:{music}:ro",
                        "-v", f"{nd_data}:/data", "-e", f"ND_MUSICFOLDER={music}", "-e", "ND_DATAFOLDER=/data",
                        "-e", "ND_SCANNER_SCHEDULE=0", "-e", "ND_ENABLEEXTERNALSERVICES=false",
                        "-e", "ND_ENABLEINSIGHTSCOLLECTOR=false", f"docker.io/{IMAGE}"],
                       check=True, stdout=subprocess.DEVNULL, env=ENV)
        if not wait(lambda: httpx.get(f"{nd}/ping", timeout=2).status_code == 200):
            raise RuntimeError("Navidrome did not start")
        httpx.post(f"{nd}/auth/createAdmin", json={"username": "requiem-admin", "password": technical}, timeout=10).raise_for_status()

        def serve(on: bool) -> None:
            nonlocal server
            if not on:
                server.terminate()
                server.wait(15)
                return
            with open(temp / "server.log", "a") as log:
                server = subprocess.Popen([str(server_binary)], env=env, stdout=log, stderr=log)
            if not wait(lambda: httpx.get(f"{base}/health", timeout=2).status_code == 200, 20, 0.1):
                raise RuntimeError("requiem-server did not start: " + (temp / "server.log").read_text()[-2000:])
        serve(True)
        api = httpx.Client(base_url=base, timeout=60)
        made = api.post("/api/setup/admin", json={"username": "ana", "password": PASSWORD})
        made.raise_for_status()
        api.headers["X-Session-Id"] = made.json()["sessionId"]
        seed(music / made.json()["userId"])
        api.post("/api/rescan").raise_for_status()
        songs: list[dict] = []

        def found():
            answer = api.get("/api/library/search3", params={"query": "", "songCount": 9}).json()
            songs[:] = answer["subsonic-response"].get("searchResult3", {}).get("song", [])
            return len(songs) == len(SONGS)
        if not wait(found, 30):
            raise RuntimeError("the songs were not indexed")
        by_title = {s["title"]: s["id"] for s in songs}
        api.get("/api/library/createPlaylist", params={"name": "Para el viaje", "songId": [by_title[s[0]] for s in SONGS]}).raise_for_status()
        desk = Desk(app, pictures, home)
        part(report, desk, base, api, serve)
    finally:
        if desk is not None:
            shutil.copy(home / "app.log", pictures / f"{part.__name__}.log")
            desk.close()
        if server is not None:
            server.terminate()
            server.wait(15)
        subprocess.run(["docker", "rm", "-f", container], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        shutil.rmtree(temp, ignore_errors=True)
    return report


def main(argv: list[str]) -> int:
    server_binary, app = (Path(a).resolve() for a in argv[:2])
    pictures = Path(argv[2] if len(argv) > 2 else ROOT / "runtime/app-linux/pictures").resolve()
    pictures.mkdir(parents=True, exist_ok=True)
    parts = [part for part in (use, gone_and_saved, tray_and_menu) if len(argv) < 4 or part.__name__ == argv[3]]
    with ThreadPoolExecutor() as pool:
        reports = list(pool.map(lambda part: lab(part, server_binary, app, pictures), parts))
    print(json.dumps({"checks": [c for r in reports for c in r.checks],
                      "measures": {k: v for r in reports for k, v in r.measures.items()}}, indent=1, ensure_ascii=False))
    return 1 if not reports or any(r.failed for r in reports) else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

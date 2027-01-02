"""The iPhone app (#55) in Apple's simulator, against the real server and a real Navidrome. On a Mac; app-ios.yml runs it.

    python tools/lab/iphone_lab.py path/to/Requiem.app path/to/requiem-server [pictures folder]

What the window of Linux (phone_app_lab.py) cannot say: AVPlayer, the locked screen, the downloads that iOS makes by
itself and the Keychain. `iphone/Hands.swift` presses; what the app keeps in its folder says what really happened.
A simulator is not an iPhone: nobody calls, and its screen lock saves no power.
NAVIDROME_BINARY is the program of Navidrome. DEVICE is the kind of iPhone, and RUNTIME its iOS.
"""
from __future__ import annotations

import contextlib
import json
import os
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from installed_app_lab import LIST, PASSWORD, SECONDS, TITLES, Report, Served, wait

APP = "io.github.davalonie.requiem"
HERE = Path(__file__).resolve().parent


def simctl(*args: str, **more) -> str:
    return subprocess.run(["xcrun", "simctl", *args], check=True, capture_output=True, text=True, timeout=300, **more).stdout


class Https:
    """`https` before the server, with an authority of its own that the simulator is told to trust: the page, AVPlayer and the
    downloads of iOS each ask for themselves whether the certificate is good."""

    def __init__(self, port: int, folder: Path):
        self.to, self.authority = port, folder / "authority.pem"
        (folder / "leaf.ext").write_text("subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n")
        (folder / "authority.cnf").write_text("[req]\ndistinguished_name=n\nx509_extensions=v\nprompt=no\n[n]\nCN=Requiem lab\n[v]\n"
                                              "basicConstraints=critical,CA:TRUE\nkeyUsage=critical,keyCertSign\nsubjectKeyIdentifier=hash\n")
        for command in ("req -x509 -newkey rsa:2048 -nodes -days 30 -config authority.cnf -keyout authority.key -out authority.pem",
                        "req -newkey rsa:2048 -nodes -subj /CN=localhost -keyout leaf.key -out leaf.csr",
                        "x509 -req -in leaf.csr -CA authority.pem -CAkey authority.key -CAcreateserial -days 30 -extfile leaf.ext -out leaf.pem"):
            subprocess.run(["openssl", *command.split()], check=True, cwd=folder, capture_output=True)
        self.context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.context.load_cert_chain(folder / "leaf.pem", folder / "leaf.key")
        self.door = socket.create_server(("127.0.0.1", 0))
        self.base = f"https://localhost:{self.door.getsockname()[1]}"
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self) -> None:
        while True:
            threading.Thread(target=self.carry, args=(self.door.accept()[0],), daemon=True).start()

    def carry(self, raw: socket.socket) -> None:
        with contextlib.suppress(OSError), self.context.wrap_socket(raw, server_side=True) as near:
            with socket.create_connection(("127.0.0.1", self.to), 5) as far:
                far.settimeout(None)
                back = threading.Thread(target=self.pour, args=(far, near), daemon=True)
                back.start()
                self.pour(near, far)
                back.join()

    @staticmethod
    def pour(one: socket.socket, other: socket.socket) -> None:
        with contextlib.suppress(OSError):
            while data := one.recv(65_536):
                other.sendall(data)
        with contextlib.suppress(OSError):
            other.shutdown(socket.SHUT_RDWR)


class Iphone:
    def __init__(self, app: Path, pictures: Path, port: int):
        self.pictures, self.folder, self.turn = pictures, Path(tempfile.mkdtemp(prefix="requiem-iphone-lab-")).resolve(), 0
        kind, runtime = os.environ.get("DEVICE", "iPhone 16"), os.environ.get("RUNTIME", "iOS18.5")
        self.id = simctl("create", "Requiem lab", kind, runtime).strip()
        simctl("boot", self.id)
        simctl("bootstatus", self.id, "-b")
        simctl("install", self.id, str(app))
        self.https = Https(port, self.folder)
        subprocess.run(["xcodegen", "--quiet", "--spec", str(HERE / "iphone/project.yml"), "--project", str(self.folder),
                        "--project-root", str(HERE / "iphone")], check=True)
        build = ["xcodebuild", "-project", str(self.folder / "Hands.xcodeproj"), "-scheme", "Hands", "-destination", f"id={self.id}",
                 "-derivedDataPath", str(self.folder / "built")]
        with open(pictures / "hands-build.log", "wb") as log:
            subprocess.run([*build, "build-for-testing"], check=True, stdout=log, stderr=log)
        self.log = open(pictures / "hands.log", "wb")
        self.hands = subprocess.Popen([*build, "test-without-building"], stdout=self.log, stderr=self.log,
                                      env={**os.environ, "TEST_RUNNER_REQUIEM_LAB": str(self.folder)})

    def do(self, what: str, text: str = "", seconds: float = 90, **more):
        self.turn += 1
        new = self.folder / "order.new"
        new.write_text(json.dumps({"what": what, "text": text, **more}))
        new.rename(self.folder / f"order-{self.turn}.json")
        answer = self.folder / f"answer-{self.turn}.json"
        if not wait(lambda: answer.exists() or self.hands.poll() is not None, seconds, 0.05) or not answer.exists():
            raise RuntimeError(f"the hands did not answer to {what} {text}")
        return json.loads(answer.read_text())["said"]

    def sees(self, text: str, seconds: float = 15, **more) -> bool:
        return wait(lambda: self.do("sees", text, **more), seconds, 0.3)

    def tap(self, text: str, seconds: float = 15, **more) -> None:
        if not wait(lambda: self.do("tap", text, **more), seconds, 0.3):
            self.picture("nothing-to-tap")
            (self.pictures / "nothing-to-tap.txt").write_text(self.do("tree", **{k: v for k, v in more.items() if k == "system"}))
            raise RuntimeError(f"nothing to tap: {text} {more}")

    def picture(self, name: str) -> None:
        with contextlib.suppress(subprocess.SubprocessError):
            simctl("io", self.id, "screenshot", str(self.pictures / f"{name}.png"))

    def data(self) -> Path:
        return Path(simctl("get_app_container", self.id, APP, "data").strip())

    def files(self, pattern: str) -> list[Path]:
        return sorted(p for p in self.data().rglob(pattern) if p.is_file())

    def now(self) -> dict:
        """The queue as the app keeps it: a second after each change, and now and then while it sounds."""
        for file in self.files("queue-*.json"):
            said = json.loads(file.read_text())["core"]["snapshot"]
            at = {e["entryId"]: e["track"]["title"] for e in said["entries"]}
            return {"title": at.get(said.get("current")), "position": said["positionMs"], "playing": said["playWhenReady"],
                    "state": said["playback"], "titles": [at[i] for i in said["order"]], "error": said.get("lastError")}
        return {"title": None, "position": 0, "playing": False, "state": None, "titles": [], "error": None}

    def sounds(self, title: str, seconds: float = 20) -> bool:
        """It is that song, and it moves."""
        seen = []

        def moving():
            now = self.now()
            if now["title"] != title or not now["playing"]:
                seen.clear()
                return False
            seen.append(now["position"])
            return seen[-1] > seen[0]
        return wait(moving, seconds, 0.3)

    def stop(self) -> None:
        with contextlib.suppress(Exception):
            self.do("end", seconds=1)
        with contextlib.suppress(subprocess.TimeoutExpired):
            self.hands.wait(20)
        self.hands.kill()
        self.log.close()
        with contextlib.suppress(subprocess.SubprocessError):
            said = simctl("spawn", self.id, "log", "show", "--last", "30m", "--style", "compact", "--predicate",
                          'process == "Requiem" AND (eventMessage CONTAINS "requiem" OR messageType >= error)')
            (self.pictures / "app.log").write_text(said[-400_000:])
        simctl("delete", self.id)


def sign_in(phone: Iphone, base: str, password: str) -> None:
    for place, text in enumerate((base, "ana", password)):
        phone.do("type", text, place=place)
    phone.tap("Entrar", kind="button")


def use(report: Report, phone: Iphone, served: Served) -> None:
    check = report.check
    began = time.monotonic()
    phone.do("start")
    if not check("it opens and asks for an account", phone.sees("Entrar", 40, kind="button")):
        return
    report.measures["openSeconds"] = round(time.monotonic() - began, 1)
    phone.picture("1-login")
    sign_in(phone, phone.https.base, PASSWORD)
    check("a certificate that the phone does not know is refused", phone.sees("no es de confianza", 20))
    phone.picture("1-refused")
    simctl("keychain", phone.id, "add-root-cert", str(phone.https.authority))
    sign_in(phone, phone.https.base, "not-her-password")
    check("a wrong password is said", phone.sees("Usuario o contraseña incorrectos"))
    sign_in(phone, phone.https.base, PASSWORD)
    check("it opens the library", phone.sees("Biblioteca", 20))
    time.sleep(3)
    phone.picture("2-home")
    check("the session is in the Keychain, and not in a file", not phone.files("session.json"), [str(p) for p in phone.files("session*")])

    phone.tap("Biblioteca")
    phone.tap(LIST)
    check("the playlist opens with its songs", phone.sees(TITLES[2]))
    phone.picture("3-playlist")
    pressed = time.monotonic()
    phone.tap(TITLES[0])
    check("a song of the server sounds", phone.sounds(TITLES[0]), phone.now())
    report.measures["playSeconds"] = round(time.monotonic() - pressed, 1)
    check("with the whole list behind it", phone.now()["titles"] == TITLES, phone.now())

    phone.do("lock")
    time.sleep(2)
    check("with the screen locked the next one follows by itself", phone.sounds(TITLES[1], SECONDS + 15), phone.now())
    phone.do("lock")  # Any button lights it again.
    time.sleep(2)
    phone.picture("4-locked")
    (phone.pictures / "locked.txt").write_text(phone.do("tree", system=True))
    check("the locked screen says what sounds", phone.sees(TITLES[1], 5, system=True))
    phone.do("open")
    phone.do("home")
    check("and with another app in front", phone.sounds(TITLES[2], SECONDS + 15), phone.now())
    phone.do("open")

    # The server goes away in the middle of a song, and comes back.
    check("the last one", phone.sounds(TITLES[3], SECONDS + 15), phone.now())
    served.ask("off")
    time.sleep(22)
    at = phone.now()
    phone.picture("4-cut")
    served.ask("on")
    check("a song that was cut goes on, and it is the same", phone.sounds(TITLES[3], 30) and phone.now()["position"] >= at["position"], [at, phone.now()])
    phone.tap(TITLES[2])
    phone.sounds(TITLES[2])

    phone.tap("Pausar", kind="button")
    check("it pauses", wait(lambda: not phone.now()["playing"], 6, 0.3), phone.now())
    held = phone.now()
    phone.do("kill")
    phone.do("start")
    check("closed by the system, it comes back to the same song", phone.sees(TITLES[2], 30), phone.now())
    now = phone.now()
    check("in the same place, and silent", not now["playing"] and abs(now["position"] - held["position"]) < 1_500, [held, now])
    phone.tap("Reproducir audio", kind="button")
    check("and goes on from there", phone.sounds(TITLES[2]) and phone.now()["position"] >= held["position"], [held, phone.now()])
    phone.tap("Pausar", kind="button")

    # Nothing is on the phone yet: this is the small copy, which the server makes now.
    phone.tap("Más", kind="button")
    phone.tap("Ajustes y cuenta")
    phone.tap("Siempre")
    phone.picture("5-saver")
    before = len(served.ask("log"))
    phone.tap("Biblioteca")
    phone.tap(LIST)
    phone.tap(TITLES[0])
    check("saving data, a song sounds", phone.sounds(TITLES[0], 30), phone.now())
    asked = lambda: [line for line in served.ask("log")[before:].splitlines() if "requiem.playback" in line]  # noqa: E731
    wait(asked, 10, 0.5)  # It is written once the answer is over.
    said = asked()
    check("and it is the small copy", said and all("variant=ahorro" in line for line in said), said)
    phone.tap("Pausar", kind="button")

    phone.tap("Descargar playlist")
    time.sleep(0.5)
    phone.do("kill")  # iOS goes on with them.
    time.sleep(8)
    phone.do("start")
    whole = lambda: [p for p in phone.files("*.flac") if "downloads" in p.parts]  # noqa: E731
    check("the list is downloaded, also with the app closed", wait(lambda: len(whole()) == len(TITLES), 60, 0.5), [str(p) for p in phone.files("*") if "downloads" in p.parts][:20])
    time.sleep(3)

    served.ask("off")
    phone.do("kill")
    phone.do("start")
    check("without the server it opens", phone.sees("Biblioteca", 40))
    phone.tap("Biblioteca")
    phone.tap(LIST)
    phone.picture("5-away")
    phone.tap(TITLES[3])
    check("and what was downloaded sounds", phone.sounds(TITLES[3]), phone.now())
    phone.tap("Pausar", kind="button")
    served.ask("on")
    heard = lambda: json.loads(served.ask("heard"))["count"]  # noqa: E731
    check("what was heard is in the history", wait(lambda: heard() >= 2, 60, 2), heard())

    phone.tap("Más", kind="button")
    phone.tap("Ajustes y cuenta")
    phone.tap("Cerrar sesión", kind="button")
    phone.tap("Cerrar sesión", kind="button")
    check("signing out comes back to the start", phone.sees("Entrar", kind="button"))
    check("with nothing left behind", wait(lambda: not phone.files("queue-*.json"), 6, 0.3), [str(p) for p in phone.files("queue-*")])


def main(argv: list[str]) -> int:
    app, server = (Path(a).resolve() for a in argv[:2])
    pictures = Path(argv[2] if len(argv) > 2 else HERE.parents[1] / "runtime/iphone-lab").resolve()
    pictures.mkdir(parents=True, exist_ok=True)
    os.environ["REQUIEM_SERVER"] = str(server)
    report, served, phone = Report(), None, None
    try:
        served = Served([sys.executable, str(HERE / "installed_app_lab.py"), "serve"])
        phone = Iphone(app, pictures, int(served.base.rsplit(":", 1)[1]))
        use(report, phone, served)
    except Exception as error:  # noqa: BLE001 - a crash is a failed run, with what passed before it
        report.check("the lab ran to the end", False, f"{type(error).__name__}: {error}"[:2000])
    finally:
        if phone is not None:
            phone.picture("9-last")
            phone.stop()
        if served is not None:
            with contextlib.suppress(Exception):
                (pictures / "server.log").write_text(served.ask("log"), encoding="utf-8")
                served.stop()
    print(json.dumps({"checks": report.checks, "measures": report.measures}, indent=1, ensure_ascii=False))
    return 1 if any(not c["ok"] for c in report.checks) or not report.checks else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

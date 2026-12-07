"""Recorrido de instalacion antes de publicar una beta (#24), con el Compose y las imagenes que se van a distribuir.

En un proyecto temporal con carpetas propias: arranca desde una carpeta vacia, crea el primer administrador (#19, #20),
da de alta a una segunda persona desde el panel y comprueba su biblioteca y su cuenta de Aurral (#21), registra una
escucha suya y comprueba que el historial del administrador sigue vacio (#22). Despues reinicia con las mismas
carpetas y repite las comprobaciones. Nunca toca otra instalacion: su proyecto y su puerto son propios.

Uso: python3 tools/release/stack_smoke.py --image ghcr.io/davalonie/requiem:0.9.0 [--compose dist/0.9.0/compose.yaml]
"""
import argparse
import json
import os
import shutil
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Stack:
    def __init__(self, image, compose):
        (ROOT / "runtime").mkdir(exist_ok=True)
        self.dir = Path(tempfile.mkdtemp(prefix="requiem-smoke-", dir=ROOT / "runtime"))
        shutil.copy(compose, self.dir / "compose.yaml")
        self.port = free_port()
        self.project = "requiem-smoke-" + uuid.uuid4().hex[:8]
        self.env = {**os.environ, "MUSIC_IMAGE": image, "MUSIC_PORT": str(self.port), "MUSIC_COOKIE_SECURE": "false",
                    "MUSIC_UID": str(os.getuid()), "MUSIC_GID": str(os.getgid())}
        self.env.pop("COMPOSE_FILE", None)
        docker_config = os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config"))
        self.docker = ["docker", "--config", docker_config]
        self.compose = [*self.docker, "compose", "-p", self.project, "--project-directory", str(self.dir), "-f",
                        str(self.dir / "compose.yaml")]
        self.image = image

    def run(self, *args, input=None):
        result = subprocess.run([*self.compose, *args], env=self.env, capture_output=True, text=True, input=input)
        if result.returncode:
            raise SystemExit(f"docker compose {' '.join(args)} ha fallado:\n{result.stderr[-2000:]}")
        return result.stdout

    def up(self):
        self.run("up", "-d", "--no-build", "--wait", "--wait-timeout", "180")

    def call(self, path, body=None, session=None, method=None):
        request = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method or ("POST" if body is not None else "GET"),
                                         data=json.dumps(body).encode() if body is not None else None,
                                         headers={"Content-Type": "application/json", **({"X-Session-Id": session} if session else {})})
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return json.loads(response.read() or b"null")
        except urllib.error.HTTPError as exc:
            raise SystemExit(f"{path}: HTTP {exc.code} {exc.read()[:300]!r}") from None

    def login(self, username, password):
        return self.call("/api/login", {"username": username, "password": password})["sessionId"]

    def destroy(self):
        subprocess.run([*self.compose, "down", "-v"], env=self.env, capture_output=True)
        # The init service made runtime/ as root: remove it with the same image, as root, inside the folder only.
        subprocess.run([*self.docker, "run", "--rm", "--network", "none", "--user", "0:0", "--entrypoint", "rm",
                        "-v", f"{self.dir}:/w", self.image, "-rf", "/w/runtime"], capture_output=True)
        shutil.rmtree(self.dir, ignore_errors=True)


def songs(stack, session):
    found = stack.call("/api/library/search3?query=&songCount=50", session=session)
    return [s for s in found["subsonic-response"]["searchResult3"].get("song", [])]


def plays(stack, session):
    return stack.call("/api/listening/summary?period=always", session=session)["count"]


def check(condition, message):
    if not condition:
        raise SystemExit("FALLO: " + message)
    print("ok ·", message)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--image", required=True, help="Imagen de Requiem que se va a distribuir")
    parser.add_argument("--compose", type=Path, default=ROOT / "compose.yaml", help="compose.yaml que se va a distribuir")
    parser.add_argument("--keep", action="store_true", help="No borrar el proyecto al terminar (para investigar un fallo)")
    args = parser.parse_args()
    stack = Stack(args.image, args.compose.resolve(strict=True))
    try:
        stack.up()
        check(stack.call("/api/setup") == {"needsAdmin": True}, "una instalacion vacia pide crear el administrador")
        admin = stack.call("/api/setup/admin", {"username": "admin", "password": "smoke-admin-1"})["sessionId"]
        check(stack.call("/api/me", session=admin)["admin"] is True, "el primer alta es administradora")
        bea = stack.call("/api/admin/accounts", {"username": "bea", "password": "smoke-bea-12"}, session=admin)
        check(bea["library_id"] and bea["aurral"] == "ready", "el panel da a bea su biblioteca y su cuenta de Aurral")
        session = stack.login("bea", "smoke-bea-12")
        # A 60-second tone in bea's folder, written by the container as the install's owner.
        stack.run("exec", "-T", "music", "ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=60",
                  "-metadata", "title=Prueba de humo", "-metadata", "artist=Requiem", "-c:a", "aac",
                  f"/music/{bea['user_id']}/prueba.m4a")
        stack.call("/api/rescan", {}, session=session)
        for _ in range(60):
            if songs(stack, session):
                break
            time.sleep(1)
        song = songs(stack, session)
        check([s["title"] for s in song] == ["Prueba de humo"], "bea ve la cancion de su biblioteca")
        check(songs(stack, admin) == [], "el administrador no ve la biblioteca de bea")
        now = int(time.time())
        stack.call("/api/listening/events", {"id": str(uuid.uuid4()), "started_at": now - 70, "listened_seconds": 60, "track": {
            "source": "navidrome", "source_id": song[0]["id"], "title": "Prueba de humo", "artist": "Requiem", "duration": 60}},
            session=session)
        check(plays(stack, session) == 1 and plays(stack, admin) == 0, "la escucha cuenta para bea y no para el administrador")
        stack.run("down")
        stack.up()
        check(stack.call("/api/setup") == {"needsAdmin": False}, "tras reiniciar ya no se pide crear el administrador")
        admin, session = stack.login("admin", "smoke-admin-1"), stack.login("bea", "smoke-bea-12")
        check(stack.call("/api/me", session=session)["userId"] == bea["user_id"], "bea conserva su identidad")
        check(len(songs(stack, session)) == 1 and songs(stack, admin) == [], "cada cuenta conserva su biblioteca")
        check(plays(stack, session) == 1 and plays(stack, admin) == 0, "cada cuenta conserva su historial")
        print(f"Recorrido completo con {args.image}.")
    finally:
        if args.keep:
            print(f"Proyecto conservado: {stack.project} en {stack.dir} (puerto {stack.port}).")
        else:
            stack.destroy()


if __name__ == "__main__":
    main()

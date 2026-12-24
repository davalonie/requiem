"""Compose files to attach to a release (#24): compose.yaml with the image pinned to that version and its add-ons.

Uso: python3 tools/release/assets.py 0.9.0 [--out runtime/release/0.9.0]
Then attach them to the release:  gh release upload v0.9.0 runtime/release/0.9.0/*.yaml
"""
import argparse
import os
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
IMAGE = "ghcr.io/davalonie/requiem"
ADDONS = ("compose.minimo.yaml", "compose.authentik.yaml")
TAGS = 3   # init, convert and music


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("version", help="Version without the v, for example 0.9.0")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?", args.version):
        parser.error("Version invalida")
    out = (args.out or ROOT / "runtime/release" / args.version).resolve()
    out.mkdir(parents=True, exist_ok=True)
    for name in ("compose.yaml", "compose.minimo.yaml"):
        text = (ROOT / name).read_text()
        if text.count(f"{IMAGE}:latest") != TAGS:
            raise SystemExit(f"{name} debe nombrar {IMAGE}:latest en init, convert y music")
        (out / name).write_text(text.replace(f"{IMAGE}:latest", f"{IMAGE}:{args.version}"))
    shutil.copy(ROOT / "compose.authentik.yaml", out)
    docker = ["docker", "--config", os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config")), "compose"]
    # Example values for the variables the Authentik add-on requires; only to validate the files.
    env = {**os.environ, "MUSIC_PUBLIC_ORIGIN": "https://musica.ejemplo.es", "MUSIC_OIDC_ISSUER": "https://auth.ejemplo.es/application/o/requiem/",
           "MUSIC_OIDC_CLIENT_ID": "requiem", "NAVIDROME_URL": "http://navidrome.ejemplo.es:4533"}
    env.pop("COMPOSE_FILE", None)
    env.pop("MUSIC_IMAGE", None)
    for files in (["compose.yaml"], ["compose.minimo.yaml"], ["compose.yaml", "compose.authentik.yaml"]):
        subprocess.run([*docker, *sum((["-f", f] for f in files), []), "config", "--quiet"], cwd=out, env=env, check=True)
    for name in ("compose.yaml", "compose.minimo.yaml"):
        image = subprocess.run([*docker, "-f", name, "config", "--images"], cwd=out, env=env, check=True,
                               capture_output=True, text=True).stdout.split()
        if f"{IMAGE}:{args.version}" not in image or any(i.endswith(":latest") for i in image):
            raise SystemExit(f"Imagenes inesperadas en {name}: {image}")
    print(f"Listos en {out}: compose.yaml ({IMAGE}:{args.version}) y {', '.join(ADDONS)}.")
    print(f"Adjuntalos a la version:  gh release upload v{args.version} {out}/*.yaml")


if __name__ == "__main__":
    main()

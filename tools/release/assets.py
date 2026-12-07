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
ADDONS = ("compose.metadata.yaml", "compose.authentik.yaml")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("version", help="Version without the v, for example 0.9.0")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?", args.version):
        parser.error("Version invalida")
    out = (args.out or ROOT / "runtime/release" / args.version).resolve()
    out.mkdir(parents=True, exist_ok=True)
    base = (ROOT / "compose.yaml").read_text()
    if base.count(f"{IMAGE}:latest") != 2:
        raise SystemExit(f"compose.yaml debe nombrar {IMAGE}:latest en init y music")
    (out / "compose.yaml").write_text(base.replace(f"{IMAGE}:latest", f"{IMAGE}:{args.version}"))
    for name in ADDONS:
        shutil.copy(ROOT / name, out / name)
    docker = ["docker", "--config", os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config")), "compose"]
    # Example values for the variables the Authentik add-on requires; only to validate the files.
    env = {**os.environ, "MUSIC_PUBLIC_ORIGIN": "https://musica.ejemplo.es", "MUSIC_OIDC_ISSUER": "https://auth.ejemplo.es/application/o/requiem/",
           "MUSIC_OIDC_CLIENT_ID": "requiem"}
    env.pop("COMPOSE_FILE", None)
    env.pop("MUSIC_IMAGE", None)
    for files in (["compose.yaml"], ["compose.yaml", ADDONS[0]], ["compose.yaml", ADDONS[1]], ["compose.yaml", *ADDONS]):
        subprocess.run([*docker, *sum((["-f", f] for f in files), []), "config", "--quiet"], cwd=out, env=env, check=True)
    image = subprocess.run([*docker, "-f", "compose.yaml", "config", "--images"], cwd=out, env=env, check=True,
                           capture_output=True, text=True).stdout.split()
    if f"{IMAGE}:{args.version}" not in image or any(i.endswith(":latest") for i in image):
        raise SystemExit(f"Imagenes inesperadas: {image}")
    print(f"Listos en {out}: compose.yaml ({IMAGE}:{args.version}) y {', '.join(ADDONS)}.")
    print(f"Adjuntalos a la version:  gh release upload v{args.version} {out}/*.yaml")


if __name__ == "__main__":
    main()

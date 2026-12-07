"""First start of a Compose install (#19): the `init` service runs this once, as root, before the other services.

It creates the persistent folders with the configured owner and the technical keys the bundled services need, in
`keys/`. It never replaces an existing key and never changes a folder that already holds data: recreating the
containers over the same folders keeps everything. Personal resources (a user's library folder, their Aurral account)
are created when that user is created, not here. Optional integrations bring their own credentials (Last.fm,
Authentik) and are not prepared here either.

Usage (inside the image): python -m homelab.setup [ROOT]   — ROOT defaults to /srv.
"""
import os
import secrets
import sys
from pathlib import Path

# Folders under the root, each for the service that owns it.
# music/.store keeps each song once; the libraries link to it (#18).
FOLDERS = ("music-app", "cache", "music", "music/shared", "music/.store", "navidrome", "aurral", "keys")
# Keys generated on the first start: consumed by Requiem (all) and by Aurral (its own two).
KEYS = {
    "navidrome-admin.password": "Requiem's technical Navidrome administrator, who creates users and libraries",
    "aurral-admin.password": "Aurral's administrator, used by Requiem to create each user's Aurral account",
    "aurral.key": "Aurral's API key for its first configuration",
    "metadata-proxy.key": "the internal metadata gateway (compose.metadata.yaml); unused while it is off",
}


def _own(path, uid, gid):
    os.chown(path, uid, gid)


MANAGED = "managed"   # marks an install whose accounts Requiem manages


def prepare(root, uid, gid):
    """Create what is missing under root, owned by uid:gid. Returns the paths created."""
    root = Path(root)
    created = []
    # Navidrome's folder is new only on a new install. Only then does Requiem manage the accounts (#20): an install
    # updated from an earlier layout keeps its own Navidrome users and its usual sign-in.
    fresh = not (root / "navidrome").exists()
    for name in FOLDERS:
        folder = root / name
        if not folder.exists():
            folder.mkdir(parents=True, mode=0o700 if name in ("keys", "music/.store") else 0o755)
            created.append(folder)
            _own(folder, uid, gid)
        elif not any(folder.iterdir()) and folder.stat().st_uid == 0:
            # Docker creates a missing bind-mount source as an empty folder owned by root.
            _own(folder, uid, gid)
    for name in KEYS:
        path = root / "keys" / name
        try:
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        except FileExistsError:
            continue
        with os.fdopen(fd, "w") as f:
            f.write(secrets.token_urlsafe(40) + "\n")
        _own(path, uid, gid)
        created.append(path)
    if fresh:
        marker = root / "keys" / MANAGED
        os.close(os.open(marker, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600))
        _own(marker, uid, gid)
        created.append(marker)
    return created


def check_writable(root, uid):
    """Folders the services cannot write to (an existing folder of another owner): told, never changed."""
    root = Path(root)
    return [root / name for name in FOLDERS
            if (root / name).exists() and (root / name).stat().st_uid not in (uid, 0) and name != "music"]


def main(argv):
    root = Path(argv[1] if len(argv) > 1 else "/srv")
    uid, gid = int(os.environ.get("MUSIC_UID", "1000")), int(os.environ.get("MUSIC_GID", "1000"))
    created = prepare(root, uid, gid)
    for path in created:
        print(f"Creado {path.relative_to(root)}")
    problems = check_writable(root, uid)
    for path in problems:
        print(f"{path.relative_to(root)} pertenece a otro usuario: los servicios usan {uid}:{gid}", file=sys.stderr)
    if not created:
        print("Carpetas y claves ya preparadas; no se ha cambiado nada.")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

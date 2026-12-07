"""Authenticated encryption for credentials at rest; keys never enter the DB."""
import os
import tempfile
from pathlib import Path

from cryptography.fernet import Fernet


def cipher(data_dir: Path) -> Fernet:
    configured = os.environ.get("MUSIC_SECRET_KEY_FILE")
    path = Path(configured) if configured else data_dir / "credential.key"
    if not configured and not path.exists():
        fd, temporary = tempfile.mkstemp(prefix=".key-", dir=data_dir)
        try:
            with os.fdopen(fd, "wb") as f:
                f.write(Fernet.generate_key())
                f.flush()
                os.fsync(f.fileno())
            try:
                os.link(temporary, path)  # atomic creation, no partial key readers
            except FileExistsError:
                pass
        finally:
            os.unlink(temporary)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as f:
        key = f.read(128).strip()
    return Fernet(key)


def check_key(data_dir: Path) -> None:
    """Refuse to start when there is encrypted data but its key is gone (#19): a new key would make it unreadable.
    The key is credential.key in the data folder (or MUSIC_SECRET_KEY_FILE) and belongs in every backup."""
    import sqlite3
    configured = os.environ.get("MUSIC_SECRET_KEY_FILE")
    path = Path(configured) if configured else data_dir / "credential.key"
    if path.exists():
        return
    found = []
    for name, query in (("requiem.db", "SELECT 1 FROM sessions LIMIT 1"), ("music.db", "SELECT 1 FROM credentials LIMIT 1")):
        db_file = data_dir / name
        if not db_file.exists():
            continue
        try:
            with sqlite3.connect(f"file:{db_file}?mode=ro", uri=True) as c:
                if c.execute(query).fetchone():
                    found.append(name)
        except sqlite3.Error:
            continue
    if found:
        raise RuntimeError(f"There is encrypted data in {', '.join(found)} but its key {path} is missing: "
                           "restore credential.key from the backup instead of starting with a new one")

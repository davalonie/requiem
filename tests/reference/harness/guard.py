"""Refuse any reference run that could write to a real installation (#74).

Scenarios log in, delete playlists and post listens. They may only run against a
backend that the harness started itself, with a data folder it created, behind
the fake Navidrome. This module holds those rules for both targets: the 0.X
server in-process and, later, the 1.0 server as a loopback child process.
"""
from __future__ import annotations

import ipaddress
import os
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

TEMP_PREFIX = "requiem-reference-"
LOOPBACK_NAMES = {"localhost"}


class Refused(RuntimeError):
    pass


def _inside_temp(path: Path, temp_root: Path) -> bool:
    system_temp = Path(tempfile.gettempdir()).resolve()
    root = temp_root.resolve()
    return (root.name.startswith(TEMP_PREFIX) and root.parent == system_temp
            and Path(path).resolve().is_relative_to(root))


def require_reference_environment(repo_root: Path, temp_root: Path) -> None:
    """In-process 0.X: every writable path is in the run's own temporary folder; no local .env leaks in."""
    if (repo_root / ".env").exists():
        raise Refused("a .env file at the repository root would configure the reference server; move it away")
    for name in ("REQUIEM_DATA_DIR", "MUSIC_DIR", "MUSIC_KEYS_DIR", "MUSIC_CACHE_DIR", "REQUIEM_LOW_DIR"):
        value = os.environ.get(name)
        if not value or not _inside_temp(Path(value), temp_root):
            raise Refused(f"{name} must point inside the run's temporary folder, not {value!r}")
    check_navidrome(os.environ.get("NAVIDROME_URL", ""))


def check_navidrome(url: str) -> None:
    if urlsplit(url).hostname != "navidrome.reference.invalid":
        raise Refused(f"the reference server must talk to the fake Navidrome, not {url!r}")


def check_http_target(base_url: str, launched_by_harness: bool, data_dir: Path, temp_root: Path) -> None:
    """A 1.0 server under test: loopback only, started by the harness, with a data folder the harness made."""
    parts = urlsplit(base_url)
    host = parts.hostname or ""
    try:
        loopback = ipaddress.ip_address(host).is_loopback
    except ValueError:
        loopback = host in LOOPBACK_NAMES
    if parts.scheme != "http" or not loopback:
        raise Refused(f"captures only drive a loopback lab server, not {base_url!r}")
    if not launched_by_harness:
        raise Refused("captures only drive a server the harness started; replaying writes on another install is refused")
    if not _inside_temp(data_dir, temp_root):
        raise Refused(f"the server's data folder {data_dir} is not a reference temporary folder")

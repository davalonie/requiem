"""First start of a Compose install (#19): folders and technical keys prepared once, never replaced, and a start
refused when encrypted data has lost its key."""
import json
import os
import sqlite3

import pytest

import db
from homelab import integrations, setup, store
from services.credentials import check_key, cipher


def test_first_start_prepares_folders_and_keys_and_a_second_changes_nothing(tmp_path, monkeypatch):
    uid, gid = os.getuid(), os.getgid()
    # The container's user is whoever runs the tests (1001 on the CI runner), not the default 1000.
    monkeypatch.setenv("MUSIC_UID", str(uid))
    monkeypatch.setenv("MUSIC_GID", str(gid))
    created = setup.prepare(tmp_path, uid, gid)
    assert {p.name for p in created} >= {"music-app", "navidrome", "aurral", "keys", "shared", *setup.KEYS}
    keys = {name: (tmp_path / "keys" / name).read_text() for name in setup.KEYS}
    assert all(len(value.strip()) >= 40 for value in keys.values()) and len(set(keys.values())) == len(keys)
    assert (tmp_path / "keys").stat().st_mode & 0o777 == 0o700
    assert all((tmp_path / "keys" / name).stat().st_mode & 0o777 == 0o600 for name in setup.KEYS)
    # Recreating the containers over the same folders: nothing is created, no key changes, data stays.
    (tmp_path / "music-app" / "requiem.db").write_text("data")
    assert setup.prepare(tmp_path, uid, gid) == []
    assert {name: (tmp_path / "keys" / name).read_text() for name in setup.KEYS} == keys
    assert (tmp_path / "music-app" / "requiem.db").read_text() == "data"
    assert setup.main(["setup", str(tmp_path)]) == 0


def test_only_a_new_install_is_marked_as_managed(tmp_path):
    new, updated = tmp_path / "new", tmp_path / "updated"
    setup.prepare(new, os.getuid(), os.getgid())
    assert (new / "keys" / setup.MANAGED).is_file()
    # An install from before #19 already has Navidrome's data: it keeps its own users and sign-in.
    (updated / "navidrome").mkdir(parents=True)
    (updated / "navidrome" / "navidrome.db").write_text("users")
    setup.prepare(updated, os.getuid(), os.getgid())
    assert (updated / "keys" / "navidrome-admin.password").is_file() and not (updated / "keys" / setup.MANAGED).exists()
    assert setup.prepare(new, os.getuid(), os.getgid()) == []


def test_only_the_missing_key_is_created(tmp_path):
    setup.prepare(tmp_path, os.getuid(), os.getgid())
    (tmp_path / "keys" / "aurral.key").unlink()
    kept = (tmp_path / "keys" / "navidrome-admin.password").read_text()
    assert [p.name for p in setup.prepare(tmp_path, os.getuid(), os.getgid())] == ["aurral.key"]
    assert (tmp_path / "keys" / "navidrome-admin.password").read_text() == kept


@pytest.fixture
def data(tmp_path, monkeypatch):
    monkeypatch.setattr(db, "DB_PATH", tmp_path / "requiem.db")
    monkeypatch.delenv("MUSIC_SECRET_KEY_FILE", raising=False)
    monkeypatch.delenv("MUSIC_INTEGRATIONS_FILE", raising=False)
    return tmp_path


def test_encrypted_data_without_its_key_stops_the_start(data):
    store.init()
    check_key(data)   # nothing encrypted yet: a new key may be made
    with store.connection(write=True) as c:
        c.execute("INSERT INTO credentials VALUES ('alice','aurral','1',?)", (cipher(data).encrypt(b"token").decode(),))
    check_key(data)
    (data / "credential.key").unlink()
    with pytest.raises(RuntimeError, match="credential.key"):
        check_key(data)


def test_users_created_in_the_database_are_private_integrations_and_the_old_file_still_counts(data, monkeypatch):
    store.init()
    monkeypatch.setenv("MUSIC_AURRAL_URL", "http://aurral:3001")
    with store.connection(write=True) as c:
        c.execute("INSERT INTO integration_accounts VALUES ('alice','7',?)", ("a" * 43,))
    config = integrations.configuration()
    assert config["aurral_url"] == "http://aurral:3001" and config["bridge_origin"] == "http://music:8001"
    assert config["users"] == {"alice": {"aurral_user_id": "7", "bridge_key": "a" * 43}}
    assert integrations.bridge_owner("a" * 43) == "alice"
    legacy = data / "integrations.json"
    legacy.write_text(json.dumps({"aurral_url": "http://other:3001", "users": {"bob": {"aurral_user_id": 8, "bridge_key": "b" * 43}}}))
    monkeypatch.setenv("MUSIC_INTEGRATIONS_FILE", str(legacy))
    config = integrations.configuration()
    assert config["aurral_url"] == "http://other:3001" and set(config["users"]) == {"alice", "bob"}
    with store.connection(write=True) as c:
        c.execute("INSERT INTO integration_accounts VALUES ('carol','8',?)", ("c" * 43,))
    with pytest.raises(RuntimeError, match="shared"):
        integrations.configuration()


def test_without_a_prepared_database_only_the_file_counts(data):
    assert integrations.configuration()["users"] == {}
    assert not sqlite3.connect(data / "music.db").execute(
        "SELECT name FROM sqlite_master WHERE name='integration_accounts'").fetchone()


def test_an_install_without_a_source_catalog_starts_with_none(tmp_path, monkeypatch):
    """compose.yaml points at config/sources.json, which an install from an empty folder (#24) does not have."""
    from homelab import sources
    monkeypatch.setenv("MUSIC_SOURCES_FILE", str(tmp_path / "config" / "sources.json"))
    assert sources.catalog() == {}
    (tmp_path / "config").mkdir()
    (tmp_path / "config" / "sources.json").write_text('{"youtube:abc": {"stream": true}}')
    assert sources.catalog() == {"youtube:abc": {"stream": True}}


def test_every_runtime_folder_of_the_stack_follows_music_runtime_dir():
    """The runtime can live on another disk: no volume of compose.yaml names ./runtime without MUSIC_RUNTIME_DIR."""
    import re
    from pathlib import Path
    compose = (Path(__file__).resolve().parents[2] / "compose.yaml").read_text()
    sources = [m.group(1) for m in re.finditer(r"^\s+- (\S+):/[^:\s]*(?::ro)?$", compose, re.M) if "runtime" in m.group(1)]
    assert len(sources) >= 8
    for source in sources:
        assert source.startswith(("${MUSIC_RUNTIME_DIR:-./runtime}", "${MUSIC_DIR:-${MUSIC_RUNTIME_DIR:-./runtime}/music}")), source


def test_with_authentik_no_other_container_can_take_requiems_fixed_address():
    """Docker gives the first free address to whichever container starts first: the dynamic range must leave out
    MUSIC_PROXY_IP, or Navidrome can take it and Requiem fails with "Address already in use"."""
    import ipaddress
    import re
    from pathlib import Path
    overlay = (Path(__file__).resolve().parents[2] / "compose.authentik.yaml").read_text()
    def default(name):
        return re.search(r"\$\{" + name + r":-([^}]+)\}", overlay).group(1)
    subnet = ipaddress.ip_network(default("MUSIC_LIBRARY_SUBNET"))
    dynamic = ipaddress.ip_network(default("MUSIC_LIBRARY_IP_RANGE"))
    fixed = ipaddress.ip_address(default("MUSIC_PROXY_IP"))
    assert dynamic.subnet_of(subnet) and fixed in subnet and fixed not in dynamic

"""Requiem's accounts on a Compose install (#20, #21): each one is an ordinary Navidrome user with a private folder and
library, and an Aurral account linked to its own history. Requiem creates them through a technical Navidrome
administrator whose password the init service generated (#19); a native Navidrome administrator would see every
library, so people never get that role. Requiem's own role (`admin`: may manage accounts) lives here.

Creating an account is a sequence of steps that can each fail (Navidrome, the folder, Aurral). Every step looks for
what an earlier attempt left, so trying again completes the same account and library instead of making new ones.
"""
import asyncio
import getpass
import os
import secrets
import sys
import time
from pathlib import Path

import httpx
from fastapi import HTTPException

import db
from config import MUSIC_DIR, NAVIDROME_URL
from homelab import integrations, store
from services.credentials import cipher

ADMIN_USER = os.environ.get("MUSIC_NAVIDROME_ADMIN", "requiem-admin")
AURRAL_ADMIN = os.environ.get("MUSIC_AURRAL_ADMIN", "homelab-admin")
_lock = asyncio.Lock()


def keys_dir():
    value = os.environ.get("MUSIC_KEYS_DIR")
    return Path(value) if value else None


def managed():
    """Requiem manages the accounts only on an install the init service created from scratch (keys/managed).
    One updated from an earlier layout keeps its Navidrome users and its usual sign-in."""
    folder = keys_dir()
    return bool(folder and (folder / "managed").is_file())


def _key(name):
    if not managed():
        raise HTTPException(503, "this install does not manage its accounts")
    return (keys_dir() / name).read_text().strip()


def init():
    store.init()   # the accounts tables are part of the music database's schema (version 6)


def row(username=None, user_id=None):
    init()
    with store.connection() as c:
        found = c.execute("SELECT * FROM accounts WHERE username=? OR user_id=?", (username, user_id)).fetchone()
    return dict(found) if found else None


def listing():
    init()
    with store.connection() as c:
        return [dict(r) for r in c.execute("SELECT username,user_id,role,state,library_id,aurral,error,created "
                                           "FROM accounts ORDER BY created")]


def set_state(username, state):
    with store.connection(write=True) as c:
        c.execute("UPDATE accounts SET state=? WHERE username=?", (state, username))


def check_active(user_id):
    """Refuse signing in to an account an administrator disabled (#21)."""
    # Installs that do not manage their accounts have none to disable.
    found = row(user_id=str(user_id)) if user_id and managed() else None
    if found and found["state"] == "disabled":
        raise HTTPException(403, "this account is disabled")


def is_admin(user_id):
    found = row(user_id=str(user_id)) if user_id and managed() else None
    return bool(found and found["role"] == "admin" and found["state"] == "active")


def needs_admin():
    """A managed install with no administrator yet: the first person to open it creates one (documented)."""
    if not managed():
        return False
    init()
    with store.connection() as c:
        return c.execute("SELECT 1 FROM accounts WHERE role='admin' AND user_id IS NOT NULL").fetchone() is None


def claim_setup(username):
    """Reserve the first administrator for this name, atomically. A retry with the same name may go on."""
    init()
    with store.connection(write=True) as c:   # BEGIN IMMEDIATE: one claim at a time
        if c.execute("SELECT 1 FROM accounts WHERE role='admin' AND user_id IS NOT NULL").fetchone():
            raise HTTPException(409, "the administrator already exists")
        held = c.execute("SELECT username FROM setup_claim WHERE id=1").fetchone()
        if held and held[0].casefold() != username.casefold():
            raise HTTPException(409, "another administrator is being created")
        if not held:
            c.execute("INSERT INTO setup_claim VALUES (1, ?, ?)", (username, int(time.time())))


# ── Navidrome ────────────────────────────────────────────────────────────────

async def _nd(client, method, path, token=None, **kw):
    headers = {"x-nd-authorization": f"Bearer {token}"} if token else {}
    r = await client.request(method, NAVIDROME_URL + path, headers=headers, **kw)
    return r


_admin_token = (None, 0.0)   # (token, when): Navidrome limits sign-ins, so a removal does not sign in each time


async def _nd_admin(client):
    """The technical administrator's token; created on first use (Navidrome only allows it while it has no users).
    Reused for an hour: its tokens last far longer, and Navidrome refuses quick repeated sign-ins (HTTP 429)."""
    global _admin_token
    token, when = _admin_token
    if token and time.monotonic() - when < 3600:
        return token
    password = _key("navidrome-admin.password")
    r = await _nd(client, "POST", "/auth/login", json={"username": ADMIN_USER, "password": password})
    if r.status_code == 401:
        r = await _nd(client, "POST", "/auth/createAdmin", json={"username": ADMIN_USER, "password": password})
    if r.status_code != 200:
        raise HTTPException(502, f"Navidrome refused the technical administrator (HTTP {r.status_code})")
    _admin_token = (r.json()["token"], time.monotonic())
    return _admin_token[0]


async def song_file(song_id: str) -> dict:
    """Where a song really is: its library and its path inside it. The Subsonic API only reports a made-up
    `Artist/Album/Title` path, so this asks Navidrome's own API as the technical administrator."""
    async with httpx.AsyncClient(timeout=10, trust_env=False, follow_redirects=False) as client:
        token = await _nd_admin(client)
        song = _ok(await _nd(client, "GET", f"/api/song/{song_id}", token), "find the song")
    if not isinstance(song, dict) or not song.get("path") or song.get("libraryId") is None:
        raise HTTPException(502, "Navidrome did not say where the song is")
    return {"library_id": int(song["libraryId"]), "path": str(song["path"])}


def _ok(r, what):
    if r.status_code not in (200, 201):
        raise HTTPException(502, f"Navidrome could not {what} (HTTP {r.status_code})")
    return r.json() if r.content else None


async def _navidrome_user(client, token, username, password):
    users = _ok(await _nd(client, "GET", "/api/user", token), "list users")
    existing = next((u for u in users if u["userName"].casefold() == username.casefold()), None)
    if existing is None:
        return _ok(await _nd(client, "POST", "/api/user", token, json={
            "userName": username, "name": username, "password": password, "isAdmin": False}), "create the user")
    if existing.get("isAdmin"):
        raise HTTPException(409, "that name belongs to a Navidrome administrator")
    # Left by an earlier attempt that failed later: only whoever knows its password continues it.
    check = await _nd(client, "POST", "/auth/login", json={"username": username, "password": password})
    if check.status_code != 200:
        raise HTTPException(409, "that user name is already taken")
    return existing


async def _library(client, token, user_id, username):
    path = f"{MUSIC_DIR.rstrip('/')}/{user_id}"
    Path(path).mkdir(mode=0o755, exist_ok=True)
    libraries = _ok(await _nd(client, "GET", "/api/library", token), "list libraries")
    library = next((lib for lib in libraries if lib["path"].rstrip("/") == path), None)
    if library is None:
        library = _ok(await _nd(client, "POST", "/api/library", token, json={
            "name": f"{username} (privada)", "path": path, "defaultNewUsers": False}), "create the library")
    _ok(await _nd(client, "PUT", f"/api/user/{user_id}/library", token, json={"libraryIds": [int(library["id"])]}),
        "assign the library")
    return int(library["id"])


async def set_password(user_id, password):
    async with httpx.AsyncClient(timeout=15, trust_env=False, follow_redirects=False) as client:
        token = await _nd_admin(client)
        user = _ok(await _nd(client, "GET", f"/api/user/{user_id}", token), "read the user")
        _ok(await _nd(client, "PUT", f"/api/user/{user_id}", token, json={**user, "password": password}),
            "change the password")
    db.delete_user_sessions(str(user_id))


# ── Aurral ───────────────────────────────────────────────────────────────────

def _aurral_password(user_id, new=None):
    """The random password of the user's Aurral account, kept encrypted so a later retry or relink can use it."""
    box = cipher(db.DB_PATH.parent)
    with store.connection(write=True) as c:
        if new is not None:
            c.execute("INSERT INTO credentials VALUES (?, 'aurral_password', ?, ?) ON CONFLICT(owner,service) "
                      "DO UPDATE SET token=excluded.token", (user_id, user_id, box.encrypt(new.encode()).decode()))
            return new
        found = c.execute("SELECT token FROM credentials WHERE owner=? AND service='aurral_password'", (user_id,)).fetchone()
    return box.decrypt(found[0].encode()).decode() if found else None


async def _aurral(user_id, username):
    origin = integrations.aurral_origin()
    async with httpx.AsyncClient(timeout=15, trust_env=False, follow_redirects=False) as client:
        admin_password = _key("aurral-admin.password")
        # Aurral's first configuration; it answers 403 once done.
        await client.post(origin + "/api/onboarding/complete", headers={"X-API-Key": _key("aurral.key")}, json={
            "authUser": AURRAL_ADMIN, "authPassword": admin_password,
            "security": {"localNetworkBypass": {"enabled": False}}, "downloadFolderPath": "/config/library"})
        r = await client.post(origin + "/api/auth/login", json={"username": AURRAL_ADMIN, "password": admin_password})
        if r.status_code != 200:
            raise HTTPException(502, f"Aurral refused its administrator (HTTP {r.status_code})")
        auth = {"Authorization": "Bearer " + r.json()["token"]}
        try:
            users = (await client.get(origin + "/api/users/", headers=auth)).json()
            remote = next((u for u in users if u.get("username", "").casefold() == username.casefold()), None)
            password = _aurral_password(user_id)
            if remote is None:
                password = _aurral_password(user_id, secrets.token_urlsafe(24))
                r = await client.post(origin + "/api/users/", headers=auth, json={
                    "username": username, "password": password, "role": "user", "permissions": {
                        "accessFlow": True, "addArtist": False, "addAlbum": False, "deleteArtist": False,
                        "deleteAlbum": False, "deleteTrack": False, "changeMonitoring": False}})
                if r.status_code not in (200, 201):
                    raise HTTPException(502, f"Aurral could not create the account (HTTP {r.status_code})")
                remote = r.json()
            elif password is None:
                raise HTTPException(409, "an Aurral account with that name exists and was not created by Requiem")
        finally:
            await client.post(origin + "/api/auth/logout", headers=auth)
    with store.connection(write=True) as c:
        c.execute("INSERT INTO integration_accounts VALUES (?,?,?) ON CONFLICT(owner) DO UPDATE SET "
                  "aurral_user_id=excluded.aurral_user_id", (user_id, str(remote["id"]), secrets.token_urlsafe(32)))
    await integrations.link_aurral(user_id, username, password)


# ── Creating an account ──────────────────────────────────────────────────────

def _save(username, **fields):
    init()
    with store.connection(write=True) as c:
        c.execute("INSERT INTO accounts(username, created) VALUES (?, ?) ON CONFLICT(username) DO NOTHING",
                  (username, int(time.time())))
        for name, value in fields.items():
            c.execute(f"UPDATE accounts SET {name}=? WHERE username=?", (value, username))


async def provision(username, password, role="user"):
    """Create (or complete) the account. Navidrome and the library are required; Aurral may stay pending."""
    async with _lock:
        async with httpx.AsyncClient(timeout=15, trust_env=False, follow_redirects=False) as client:
            try:
                token = await _nd_admin(client)
                user = await _navidrome_user(client, token, username, password)
                _save(username, user_id=user["id"])
                library = await _library(client, token, user["id"], username)
            except httpx.HTTPError as exc:
                raise HTTPException(502, "Navidrome is not reachable") from exc
        known = row(username=username)
        _save(username, library_id=library, role="admin" if role == "admin" or known["role"] == "admin" else "user",
              error=None)
        if role == "admin":
            with store.connection(write=True) as c:
                c.execute("DELETE FROM setup_claim")
        await finish_recommendations(username)
        return row(username=username)


async def finish_recommendations(username):
    """The Aurral part of an account: done now, or left pending with its reason for «Reintentar»."""
    account = row(username=username)
    if not integrations.configuration().get("aurral_url"):
        _save(username, aurral="off")
        return
    try:
        await _aurral(account["user_id"], account["username"])
        _save(username, aurral="ready", error=None)
    except (HTTPException, httpx.HTTPError, KeyError, ValueError) as exc:
        detail = exc.detail if isinstance(exc, HTTPException) else type(exc).__name__
        _save(username, aurral="pending", error=str(detail))


def main(argv):
    """From the server's console, for whoever runs the homelab (#21):
    docker compose exec music python -m homelab.accounts reset-password NAME
    The new password is asked privately; the account keeps its identity, library, history and role."""
    if len(argv) != 3 or argv[1] != "reset-password":
        print("Uso: python -m homelab.accounts reset-password USUARIO", file=sys.stderr)
        return 2
    account = row(username=argv[2])
    if not account or not account["user_id"]:
        print(f"No existe la cuenta {argv[2]}.", file=sys.stderr)
        return 1
    password = getpass.getpass("Nueva contraseña: ")
    if len(password) < 8 or password != getpass.getpass("Repite la contraseña: "):
        print("Las contraseñas no coinciden o tienen menos de 8 caracteres; no se ha cambiado nada.", file=sys.stderr)
        return 1
    asyncio.run(set_password(account["user_id"], password))
    print(f"Contraseña de {account['username']} cambiada; sus sesiones abiertas se han cerrado.")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))

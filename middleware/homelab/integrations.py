"""Fixed, admin-configured destinations; never accept a proxy URL from a client."""
import asyncio
import json
import logging
import os
import secrets
import sqlite3
from pathlib import Path
from urllib.parse import urlsplit

import httpx
from fastapi import HTTPException

import db
from homelab import store
from services.credentials import cipher


def fixed_origin(url):
    p = urlsplit(url)
    if (p.scheme not in {"http", "https"} or not p.hostname or p.path or p.query
            or p.fragment or p.username or p.password):
        raise ValueError("a fixed origin without credentials is required")
    return url.rstrip("/")


def configuration():
    """The private integrations: Aurral's address and, per user, their Aurral account and history key. A Compose
    install keeps the users in its database (created with each user) and takes the addresses from the environment;
    MUSIC_INTEGRATIONS_FILE, the older file written by the removed bootstrap script, is still read and wins for its users."""
    file = os.environ.get("MUSIC_INTEGRATIONS_FILE")
    config = json.loads(Path(file).read_text()) if file else {}
    if os.environ.get("MUSIC_AURRAL_URL"):
        config.setdefault("aurral_url", os.environ["MUSIC_AURRAL_URL"])
    config.setdefault("bridge_origin", os.environ.get("MUSIC_BRIDGE_ORIGIN", "http://music:8001"))
    users = dict(config.get("users", {}))
    try:
        with store.connection() as c:
            for owner, remote, key in c.execute("SELECT owner, aurral_user_id, bridge_key FROM integration_accounts"):
                users.setdefault(owner, {"aurral_user_id": remote, "bridge_key": key})
    except sqlite3.OperationalError:
        pass  # The database is not prepared yet: only the file counts.
    config["users"] = users
    remote_users, bridge_keys = set(), set()
    for entry in config.get("users", {}).values():
        remote = str(entry.get("aurral_user_id", ""))
        if remote:
            if remote in remote_users:
                raise RuntimeError("Aurral accounts cannot be shared between users")
            remote_users.add(remote)
        key = entry.get("bridge_key", "")
        if key:
            if len(key) < 43 or key in bridge_keys:
                raise RuntimeError("unique random bridge keys of at least 256 bits required")
            bridge_keys.add(key)
    return config


def account(user):
    row = configuration().get("users", {}).get(user)
    if row is None:
        raise HTTPException(503, "private integrations have not been configured for this user")
    return row


async def request_json(url, method="GET", *, headers=None, body=None, params=None):
    try:
        async with httpx.AsyncClient(timeout=10, follow_redirects=False, trust_env=False) as c:
            async with c.stream(method, url, headers=headers, json=body, params=params) as r:
                if r.status_code in (401, 403):
                    raise HTTPException(424, "linked service requires authentication or permission")
                r.raise_for_status()
                content = bytearray()
                async for chunk in r.aiter_bytes(64 * 1024):
                    content.extend(chunk)
                    if len(content) > 4 * 1024 * 1024:
                        raise ValueError("response too large")
                return json.loads(content)
    except (httpx.HTTPError, ValueError) as exc:
        raise HTTPException(502, "linked music service unavailable") from exc


def aurral_origin():
    url = configuration().get("aurral_url", "").rstrip("/")
    try:
        return fixed_origin(url)
    except ValueError as exc:
        raise HTTPException(503, "Aurral origin is not configured") from exc


def aurral_token(user):
    with store.connection() as c:
        row = c.execute("SELECT token FROM credentials WHERE owner=? AND service='aurral'", (user,)).fetchone()
    if not row:
        raise HTTPException(424, "link your Aurral account first")
    return cipher(db.DB_PATH.parent).decrypt(row[0].encode()).decode()


async def aurral_request(user, path, method="GET", body=None):
    return await request_json(aurral_origin() + path, method,
        headers={"Authorization": "Bearer " + aurral_token(user)}, body=body)


async def link_aurral(user, username, password):
    configured = account(user)
    bridge = fixed_origin(configuration().get("bridge_origin", "http://music:8001").rstrip("/"))
    key = configured.get("bridge_key")
    if not key or not configured.get("aurral_user_id"):
        raise HTTPException(503, "private history bridge has not been provisioned")
    remote = await request_json(aurral_origin() + "/api/auth/login", "POST", body={"username": username, "password": password})
    if str(remote.get("user", {}).get("id")) != str(configured.get("aurral_user_id")):
        raise HTTPException(403, "this Aurral account is not assigned to your user")
    token = remote.get("token")
    if not isinstance(token, str) or not token:
        raise HTTPException(502, "invalid Aurral login response")
    # Link only after the scoped read-only bridge has been accepted upstream. Aurral calls a Koito-compatible
    # history «koito»: the bridge serves Requiem's own ranking in that shape (internal_main.py).
    await request_json(aurral_origin() + "/api/users/me/listening-history", "PATCH",
                       headers={"Authorization": "Bearer " + token},
                       body={"koito": f"{bridge}/history/{key}", "lastfm": None, "listenbrainz": None})
    with store.connection(write=True) as c:
        c.execute("INSERT INTO credentials VALUES (?, 'aurral', ?, ?) ON CONFLICT(owner,service) DO UPDATE SET "
                  "remote_id=excluded.remote_id, token=excluded.token",
                  (user, str(remote["user"]["id"]), cipher(db.DB_PATH.parent).encrypt(token.encode()).decode()))
        c.execute("DELETE FROM aurral_unlinked WHERE owner=?", (user,))


async def link_on_login(user, username, password):
    # Only the bundled, explicitly trusted service can receive the shared bootstrap password.
    target = os.environ.get("MUSIC_AURRAL_LOGIN_ORIGIN")
    if not target:
        return
    try:
        if aurral_origin() != fixed_origin(target) or not account(user).get("aurral_user_id"):
            return
        with store.connection() as c:
            if c.execute("SELECT 1 FROM credentials WHERE owner=? AND service='aurral'", (user,)).fetchone():
                return
            if c.execute("SELECT 1 FROM aurral_unlinked WHERE owner=?", (user,)).fetchone():
                return
        async with asyncio.timeout(3):
            await link_aurral(user, username, password)
    except (HTTPException, TimeoutError, OSError, ValueError, RuntimeError):
        logging.getLogger(__name__).info("Automatic Aurral link unavailable; manual linking remains available")


def bridge_owner(key):
    if len(key) < 43:
        raise HTTPException(404, "not found")
    for user, row in configuration().get("users", {}).items():
        if secrets.compare_digest(key, row.get("bridge_key", "")):
            return user
    raise HTTPException(404, "not found")

"""Accounts of a Compose install (#20): the first administrator once, accounts that a retry completes, against a
fake Navidrome and Aurral speaking the APIs Requiem uses."""
import asyncio
import json

import httpx
import pytest
from fastapi import FastAPI, HTTPException
from fastapi.testclient import TestClient

import db
from homelab import accounts, store
from routes import setup as setup_routes


class Upstream:
    """Navidrome's native API and Aurral's, enough for creating accounts; `fail` makes one path answer 500."""

    def __init__(self):
        self.users, self.libraries, self.assigned, self.aurral = {}, [{"id": 1, "path": "/music/shared"}], {}, {}
        self.admin = None
        self.fail = set()

    def __call__(self, request):
        path, method = request.url.path, request.method
        body = json.loads(request.content) if request.content else None
        if (method, path) in self.fail or path in self.fail:
            return httpx.Response(500)
        if request.url.host == "aurral":
            return self.aurral_api(method, path, body)
        if path == "/auth/createAdmin":
            if self.admin or self.users:
                return httpx.Response(403)
            self.admin = body["password"]
            return httpx.Response(200, json={"token": "nd-admin"})
        if path == "/auth/login":
            if body["username"] == accounts.ADMIN_USER and body["password"] == self.admin:
                return httpx.Response(200, json={"token": "nd-admin"})
            user = next((u for u in self.users.values() if u["userName"] == body["username"]), None)
            return httpx.Response(200, json={"token": "t", "id": user["id"]}) if user and user["password"] == body["password"] \
                else httpx.Response(401)
        assert request.headers["x-nd-authorization"] == "Bearer nd-admin"
        if path == "/api/user" and method == "GET":
            return httpx.Response(200, json=[{k: v for k, v in u.items() if k != "password"} for u in self.users.values()])
        if path == "/api/user" and method == "POST":
            ident = f"nd{len(self.users) + 1}"
            self.users[ident] = {**body, "id": ident}
            return httpx.Response(200, json={k: v for k, v in self.users[ident].items() if k != "password"})
        if path.startswith("/api/user/") and path.endswith("/library"):
            self.assigned[path.split("/")[3]] = body["libraryIds"]
            return httpx.Response(200, json={})
        if path.startswith("/api/user/") and method == "GET":
            return httpx.Response(200, json={k: v for k, v in self.users[path.split("/")[3]].items() if k != "password"})
        if path.startswith("/api/user/") and method == "PUT":
            self.users[path.split("/")[3]]["password"] = body["password"]
            return httpx.Response(200, json={})
        if path == "/api/library" and method == "GET":
            return httpx.Response(200, json=self.libraries)
        if path == "/api/library" and method == "POST":
            self.libraries.append({"id": len(self.libraries) + 1, **body})
            return httpx.Response(200, json=self.libraries[-1])
        raise AssertionError(f"unexpected {method} {path}")

    def aurral_api(self, method, path, body):
        if path == "/api/onboarding/complete":
            return httpx.Response(200, json={})
        if path == "/api/auth/login":
            if body["username"] == accounts.AURRAL_ADMIN:
                return httpx.Response(200, json={"token": "ar-admin", "user": {"id": 0}})
            user = self.aurral.get(body["username"])
            return httpx.Response(200, json={"token": "ar-" + body["username"], "user": {"id": user["id"]}})
        if path == "/api/auth/logout":
            return httpx.Response(200, json={})
        if path == "/api/users/" and method == "GET":
            return httpx.Response(200, json=list(self.aurral.values()))
        if path == "/api/users/" and method == "POST":
            self.aurral[body["username"]] = {"id": len(self.aurral) + 10, "username": body["username"], "password": body["password"]}
            return httpx.Response(200, json=self.aurral[body["username"]])
        if path == "/api/users/me/listening-history":
            return httpx.Response(200, json={})
        raise AssertionError(f"unexpected Aurral {method} {path}")


@pytest.fixture
def stack(tmp_path, monkeypatch):
    monkeypatch.setattr(db, "DB_PATH", tmp_path / "requiem.db")
    monkeypatch.delenv("MUSIC_SECRET_KEY_FILE", raising=False)
    monkeypatch.delenv("MUSIC_INTEGRATIONS_FILE", raising=False)
    keys = tmp_path / "keys"
    keys.mkdir()
    for name in ("navidrome-admin.password", "aurral-admin.password", "aurral.key", "managed"):
        (keys / name).write_text(name + "-secret\n")
    monkeypatch.setenv("MUSIC_KEYS_DIR", str(keys))
    monkeypatch.setenv("MUSIC_AURRAL_URL", "http://aurral:3001")
    (tmp_path / "music").mkdir()
    monkeypatch.setattr(accounts, "MUSIC_DIR", str(tmp_path / "music"))
    monkeypatch.setattr(accounts, "NAVIDROME_URL", "http://navidrome:4533")
    db.init_db()
    store.init()
    upstream = Upstream()
    original = httpx.AsyncClient
    monkeypatch.setattr(httpx, "AsyncClient", lambda **kw: original(transport=httpx.MockTransport(upstream), **kw))
    return upstream, tmp_path, original


def test_without_managed_keys_there_is_no_setup(stack, monkeypatch):
    # An install updated from an earlier layout gets runtime/keys but not the marker: its usual sign-in stays.
    (stack[1] / "keys" / "managed").unlink()
    assert accounts.needs_admin() is False and accounts.is_admin("nd1") is False
    monkeypatch.delenv("MUSIC_KEYS_DIR")
    assert accounts.needs_admin() is False


def test_the_first_account_is_an_ordinary_navidrome_user_with_its_own_library_and_linked_aurral(stack):
    upstream, root, _ = stack
    assert accounts.needs_admin()
    accounts.claim_setup("ana")
    account = asyncio.run(accounts.provision("ana", "clave-de-ana", role="admin"))
    user = upstream.users[account["user_id"]]
    assert user["isAdmin"] is False and user["password"] == "clave-de-ana"
    assert (account["role"], account["state"], account["aurral"]) == ("admin", "active", "ready")
    library = next(lib for lib in upstream.libraries if lib["id"] == account["library_id"])
    assert library["path"] == f"{root}/music/{account['user_id']}" and library["defaultNewUsers"] is False
    assert (root / "music" / account["user_id"]).is_dir()
    assert upstream.assigned[account["user_id"]] == [account["library_id"]]   # never the shared default library
    assert upstream.aurral["ana"]["password"] != "clave-de-ana"
    with store.connection() as c:
        assert [tuple(r) for r in c.execute("SELECT service FROM credentials WHERE owner=? ORDER BY service", (account["user_id"],))] == [("aurral",), ("aurral_password",)]
    assert accounts.needs_admin() is False and accounts.is_admin(account["user_id"])


def test_two_concurrent_setups_leave_exactly_one_administrator(stack, monkeypatch):
    original = stack[2]

    async def signed_in(body, request, response):
        return {"username": body.username}
    # Signing in afterwards needs Navidrome's Subsonic API, covered elsewhere: here only the claim matters.
    monkeypatch.setattr(setup_routes, "login", signed_in)
    app = FastAPI()
    app.include_router(setup_routes.router)
    client = TestClient(app)

    async def both():
        async with original(transport=httpx.ASGITransport(app=app), base_url="http://test") as c:
            return await asyncio.gather(*(c.post("/api/setup/admin", json={"username": name, "password": "p-" + name})
                                          for name in ("ana", "bea")), return_exceptions=True)

    statuses = sorted(r.status_code for r in asyncio.run(both()))
    assert statuses == [200, 409]
    admins = [a for a in accounts.listing() if a["role"] == "admin"]
    assert len(admins) == 1
    assert client.get("/api/setup").json() == {"needsAdmin": False}


def test_a_retry_completes_the_same_account_and_library(stack):
    upstream, _, _ = stack
    accounts.claim_setup("ana")
    upstream.fail.add(("POST", "/api/library"))
    with pytest.raises(HTTPException, match="library"):
        asyncio.run(accounts.provision("ana", "clave", role="admin"))
    assert accounts.needs_admin()   # not finished: still pending
    with pytest.raises(HTTPException, match="being created"):
        accounts.claim_setup("intruso")
    # Someone else cannot finish it with another password.
    upstream.fail.clear()
    with pytest.raises(HTTPException, match="already taken"):
        asyncio.run(accounts.provision("ana", "otra", role="admin"))
    account = asyncio.run(accounts.provision("ana", "clave", role="admin"))
    assert len(upstream.users) == 1 and len(upstream.libraries) == 2 and account["role"] == "admin"


def test_aurral_down_leaves_recommendations_pending_and_retrying_finishes_them(stack):
    upstream, _, _ = stack
    upstream.fail.add("/api/users/")
    account = asyncio.run(accounts.provision("bea", "clave"))
    assert (account["role"], account["aurral"]) == ("user", "pending") and account["error"]
    upstream.fail.clear()
    asyncio.run(accounts.finish_recommendations("bea"))
    again = accounts.row(username="bea")
    assert (again["aurral"], again["error"]) == ("ready", None) and len(upstream.aurral) == 1


# ── #21: the administrator's panel ───────────────────────────────────────────

def signed_in(username, user_id):
    return db.create_session(username, "s", "t", None, user_id=user_id)


@pytest.fixture
def panel(stack):
    from routes import admin as admin_routes
    upstream = stack[0]
    accounts.claim_setup("ana")
    ana = asyncio.run(accounts.provision("ana", "clave-ana-1", role="admin"))
    app = FastAPI()
    app.include_router(admin_routes.router)
    client = TestClient(app)
    client.headers["X-Session-Id"] = signed_in("ana", ana["user_id"])
    return client, upstream, ana


def test_an_administrator_adds_a_fourth_person_while_running_and_an_ordinary_account_cannot(panel):
    client, upstream, _ = panel
    for name in ("bea", "carla", "dani"):
        assert client.post("/api/admin/accounts", json={"username": name, "password": "clave-" + name}).status_code == 200
    rows = client.get("/api/admin/accounts").json()["accounts"]
    assert [r["username"] for r in rows] == ["ana", "bea", "carla", "dani"]
    assert all(r["aurral"] == "ready" and r["library_id"] for r in rows)
    assert len({r["library_id"] for r in rows}) == 4 and not any(u["isAdmin"] for u in upstream.users.values())
    dani = next(r for r in rows if r["username"] == "dani")
    ordinary = TestClient(client.app, headers={"X-Session-Id": signed_in("dani", dani["user_id"])})
    assert ordinary.get("/api/admin/accounts").status_code == 403
    assert ordinary.post("/api/admin/accounts", json={"username": "eva", "password": "clave-eva1"}).status_code == 403
    assert ordinary.post("/api/admin/accounts/bea/disable").status_code == 403


def test_disabling_cuts_access_and_sessions_but_keeps_the_music(panel):
    client, upstream, _ = panel
    bea = client.post("/api/admin/accounts", json={"username": "bea", "password": "clave-bea1"}).json()
    sid = signed_in("bea", bea["user_id"])
    assert client.post("/api/admin/accounts/bea/disable").json()["state"] == "disabled"
    assert db.get_session(sid) is None
    with pytest.raises(HTTPException, match="disabled"):
        accounts.check_active(bea["user_id"])
    assert bea["user_id"] in upstream.users and accounts.row(username="bea")["library_id"] == bea["library_id"]
    assert client.post("/api/admin/accounts/bea/enable").json()["state"] == "active"
    accounts.check_active(bea["user_id"])
    assert client.post("/api/admin/accounts/ana/disable").status_code == 409   # never yourself


def test_resetting_access_keeps_identity_and_library_and_closes_sessions(panel):
    client, upstream, _ = panel
    bea = client.post("/api/admin/accounts", json={"username": "bea", "password": "clave-bea1"}).json()
    sid = signed_in("bea", bea["user_id"])
    assert client.post("/api/admin/accounts/bea/password", json={"password": "nueva-clave"}).status_code == 200
    assert upstream.users[bea["user_id"]]["password"] == "nueva-clave" and db.get_session(sid) is None
    after = accounts.row(username="bea")
    assert (after["user_id"], after["library_id"], after["aurral"]) == (bea["user_id"], bea["library_id"], "ready")


def test_the_panel_retries_pending_recommendations(panel):
    client, upstream, _ = panel
    upstream.fail.add("/api/users/")
    assert client.post("/api/admin/accounts", json={"username": "bea", "password": "clave-bea1"}).json()["aurral"] == "pending"
    upstream.fail.clear()
    assert client.post("/api/admin/accounts/bea/retry").json()["aurral"] == "ready"


def test_the_console_resets_the_only_administrator(panel, monkeypatch, capsys):
    _, upstream, ana = panel
    answers = iter(["otra-clave-1", "otra-clave-1"])
    monkeypatch.setattr(accounts.getpass, "getpass", lambda prompt: next(answers))
    assert accounts.main(["accounts", "reset-password", "ana"]) == 0
    assert upstream.users[ana["user_id"]]["password"] == "otra-clave-1"
    assert accounts.is_admin(ana["user_id"]) and accounts.row(username="ana")["library_id"] == ana["library_id"]
    assert "otra-clave" not in capsys.readouterr().out
    mismatch = iter(["una-clave-1", "distinta-1"])
    monkeypatch.setattr(accounts.getpass, "getpass", lambda prompt: next(mismatch))
    assert accounts.main(["accounts", "reset-password", "ana"]) == 1
    assert upstream.users[ana["user_id"]]["password"] == "otra-clave-1"


def test_scans_of_ordinary_accounts_are_started_by_the_technical_administrator(tmp_path, monkeypatch):
    """Navidrome refuses startScan to ordinary users («User is not authorized»), and every managed account is one."""
    from services import navidrome_client as nd
    seen = []
    original = httpx.AsyncClient

    def navidrome(request):
        seen.append(dict(request.url.params))
        return httpx.Response(200, json={"subsonic-response": {"status": "ok"}})
    monkeypatch.setattr(httpx, "AsyncClient", lambda **kw: original(transport=httpx.MockTransport(navidrome), **kw))
    monkeypatch.delenv("MUSIC_KEYS_DIR", raising=False)
    asyncio.run(nd.start_scan("bea", "s", "t"))
    assert seen[-1]["u"] == "bea"
    (tmp_path / "navidrome-admin.password").write_text("secreto\n")
    monkeypatch.setenv("MUSIC_KEYS_DIR", str(tmp_path))
    asyncio.run(nd.start_scan("bea", "s", "t"))
    assert seen[-1]["u"] == "bea"   # an updated install has no technical administrator in its Navidrome
    (tmp_path / "managed").write_text("")
    asyncio.run(nd.start_scan("bea", "s", "t", ["2:artista"]))
    import hashlib
    assert seen[-1]["u"] == "requiem-admin" and seen[-1]["target"] == "2:artista"
    assert seen[-1]["t"] == hashlib.md5(("secreto" + seen[-1]["s"]).encode()).hexdigest()
    # «Escanear biblioteca» in Ajustes goes through its own call.
    asyncio.run(nd.rescan_library("bea", "s", "t", wait_s=0))
    assert seen[-1]["u"] == "requiem-admin"

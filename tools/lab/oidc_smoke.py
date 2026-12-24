"""Offline identity integration (#77). Run with a debug server binary, PyJWT[crypto] and pexpect.

Only loopback, synthetic accounts, temporary keys, a local identity provider and a Navidrome fixture.
"""
import base64
import hashlib
import http.client
import json
import os
import secrets
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

import jwt
import pexpect
from cryptography.fernet import Fernet
from cryptography.hazmat.primitives.asymmetric import rsa


def digest(value):
    return base64.urlsafe_b64encode(hashlib.sha256(value.encode()).digest()).decode().rstrip("=")


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(body).encode())

    def do_GET(self):
        if self.path == "/.well-known/openid-configuration":
            self.reply(dict(issuer=issuer, authorization_endpoint=issuer + "/authorize",
                            token_endpoint=issuer + "/token", jwks_uri=issuer + "/keys",
                            response_types_supported=["code"], subject_types_supported=["public"],
                            id_token_signing_alg_values_supported=["RS256"]))
        elif self.path == "/keys":
            jwk = json.loads(jwt.algorithms.RSAAlgorithm.to_jwk(key.public_key()))
            self.reply(dict(keys=[dict(jwk, kid="fixture", alg="RS256", use="sig")]))
        elif self.path == "/api/user/native-1":
            assert self.headers.get("X-Requiem-User") == "ana" or self.headers.get("X-ND-Authorization") == "Bearer fixture"
            self.reply(dict(id="native-1", userName="ana", isAdmin=False, libraries=[dict(id=8, name="local")]))
        else:
            self.send_error(404)

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/auth/login":
            assert json.loads(body)["password"] == password
            self.reply(dict(id="native-1", token="fixture"))
        elif self.path == "/rest/ping":
            self.reply({"subsonic-response": {"status": "ok"}})
        elif self.path == "/token":
            params = parse_qs(body.decode())
            assert digest(params["code_verifier"][0]) == challenge
            assert self.headers["Authorization"].startswith("Basic ")
            now = int(time.time())
            claims = dict(iss=issuer, aud="client", sub="subject", nonce=nonce, iat=now, exp=now+120, groups=["members"])
            claims.update(cases[params["code"][0]])
            signed = jwt.encode(claims, key, algorithm="RS256", headers={"kid": "fixture"})
            self.reply(dict(access_token="transient", token_type="Bearer", id_token=signed))
        else:
            self.send_error(404)


def api(path, status=200, data=None, cookie=None):
    con = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
    headers = {"X-Music-Client": "web", "Content-Type": "application/json", "Origin": origin}
    if cookie:
        headers["Cookie"] = cookie
    con.request("GET" if data is None else "POST", "/api/" + path, json.dumps(data) if data is not None else None, headers)
    resp = con.getresponse()
    content = resp.read()
    assert resp.status == status, (path.split("?")[0], resp.status, status)
    assert password.encode() not in content and b"transient" not in content
    con.close()
    return resp.headers, json.loads(content) if content else {}


@contextmanager
def running():
    with tempfile.TemporaryFile() as logs:
        proc = subprocess.Popen([binary], env=env, stdout=logs, stderr=logs)
        try:
            for _ in range(100):
                if proc.poll() is not None:
                    raise RuntimeError("local server failed to start")
                try:
                    assert api("oidc/config")[1]["enabled"]
                    break
                except ConnectionRefusedError:
                    time.sleep(.05)
            yield
        finally:
            proc.terminate()
            proc.wait(timeout=10)
            logs.seek(0)
            output = logs.read()
            assert all(value.encode() not in output for value in (password, "music_session=", "transient", "code=", secret))


APPS = {"android": "io.github.davalonie.requiem", "android-debug": "io.github.davalonie.requiem.debug"}


def flow(case, outcome, mobile=None):
    global nonce, challenge
    verifier = secrets.token_urlsafe(32)
    if mobile:
        headers, _ = api("oidc/mobile?" + urlencode(dict(client=mobile, challenge=digest(verifier))), 303)
        url = headers["Location"]
    else:
        headers, data = api("oidc/web", data={})
        url = data["url"]
    browser = headers["Set-Cookie"].split(";")[0]
    params = parse_qs(urlsplit(url).query)
    nonce = params["nonce"][0]
    challenge = params["code_challenge"][0]
    assert params["code_challenge_method"] == ["S256"]
    assert params["redirect_uri"] == [origin + "/api/oidc/callback"]
    path = "oidc/callback?" + urlencode(dict(state=params["state"][0], code=case))

    def refused(answer, why):
        """The browser is told in words, and gets no session."""
        assert answer["Location"] == why
        assert not any(c.startswith("music_session=") for c in answer.get_all("Set-Cookie") or [])

    refused(api(path, 303, cookie="requiem_oidc_browser=other")[0], "/?oidc=failed")
    response, _ = api(path, 303, cookie=browser)
    refused(api(path, 303, cookie=browser)[0], "/?oidc=failed")
    if outcome != "done" and mobile:
        refused(response, f"{APPS[mobile]}://oidc/callback?error={outcome}")
        return
    if outcome != "done":
        refused(response, f"/?oidc={outcome}")
        return
    if not mobile:
        assert response["Location"] == "/?oidc=done"
        cookie = next(c.split(";")[0] for c in response.get_all("Set-Cookie") if c.startswith("music_session="))
        assert api("me", cookie=cookie)[1]["userId"] == "native-1"
        return
    location = urlsplit(response["Location"])
    assert location.scheme == APPS[mobile]
    assert location.netloc == "oidc" and location.path == "/callback"
    code = parse_qs(location.query)["code"][0]
    api("oidc/exchange", 422, dict(code=code, verifier=secrets.token_urlsafe(32)))
    payload = dict(code=code, verifier=verifier)
    _, body = api("oidc/exchange", data=payload)
    assert body["sessionId"] and body["userId"] == "native-1"
    api("oidc/exchange", 422, payload)


if __name__ == "__main__":
    binary = str(Path(sys.argv[1]).resolve())
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    password, secret = secrets.token_urlsafe(24), secrets.token_urlsafe(32)
    cases = {"ok": {}, "unlinked": {"sub": "other"}, "group": {"groups": []}, "nonce": {"nonce": "wrong"},
             "expired": {"exp": 1}, "audience": {"aud": "other"}, "issuer": {"iss": "https://other.invalid"},
             "": {}}  # the person said no at the provider
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as service:
        threading.Thread(target=service.serve_forever, daemon=True).start()
        issuer = f"http://127.0.0.1:{service.server_port}"
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        origin = f"http://127.0.0.1:{port}"
        folder = Path(tmp)
        (folder / "secret").write_text(secret)
        (folder / "credential.key").write_bytes(Fernet.generate_key())
        env = dict(PATH=os.environ["PATH"], REQUIEM_LISTEN=f"127.0.0.1:{port}", REQUIEM_DATA_DIR=tmp,
                   REQUIEM_WEB_DIR=str(folder / "empty"), NAVIDROME_URL=issuer, MUSIC_PUBLIC_ORIGIN=origin,
                   MUSIC_OIDC_ISSUER=issuer, MUSIC_OIDC_CLIENT_ID="client", MUSIC_OIDC_GROUP="members",
                   MUSIC_OIDC_SECRET_FILE=str(folder / "secret"))
        with running():
            api("login", data=dict(username="ana", password=password))
        child = pexpect.spawn(binary, ["bind-oidc", "ana", "native-1", "subject"], env=env, timeout=10)
        child.expect("Navidrome password")
        child.sendline(password)
        child.expect(pexpect.EOF)
        child.close()
        assert child.exitstatus == 0
        with sqlite3.connect(folder / "requiem.db") as db:
            encrypted = db.execute("SELECT credential FROM oidc_links").fetchone()[0]
            credential = Fernet((folder / "credential.key").read_bytes()).decrypt(encrypted)
            assert set(json.loads(credential)) == {"username", "salt", "token"}
            assert password.encode() not in credential
        with running():
            for case in cases:
                flow(case, "done" if case == "ok" else "denied" if case in ("unlinked", "group", "") else "failed")
            for client in APPS:
                flow("ok", "done", client)
                # Who has no music account linked is known only when the app redeems its code.
                flow("group", "denied", client)
                flow("nonce", "failed", client)
        service.shutdown()
        print("OIDC web, Android, debug, account link, rejected claims and one-use tickets passed")

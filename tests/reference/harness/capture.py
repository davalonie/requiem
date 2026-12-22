"""Run one reference scenario against Requiem 0.X in this process and write its capture (#74).

    python -m harness.capture scenarios/listening.json captures/0.x/listening.json

Each run gets a fresh temporary installation, a frozen clock, seeded identifiers,
the fake Navidrome and no network. The guard refuses anything else, so a capture
can never write to a real installation. Run it in its own process: the 0.X modules
read their configuration when imported.
"""
from __future__ import annotations

import base64
import gzip
import hashlib
import json
import os
import pickle
import secrets
import shutil
import socket
import sys
import tempfile
import time
import uuid
from pathlib import Path

import httpx

from . import guard, state, world
from .fake_navidrome import HOST

ROOT = Path(__file__).resolve().parents[3]
MIDDLEWARE = ROOT / "middleware"

# Response headers that are part of the contract. Everything else (date, server, …) is ignored.
KEPT_HEADERS = ("accept-ranges", "cache-control", "content-encoding", "content-range", "content-security-policy",
                "content-type", "location", "referrer-policy", "retry-after", "set-cookie", "vary",
                "www-authenticate", "x-content-type-options", "x-frame-options", "x-requiem-variante")


class Clock:
    def __init__(self, start: float):
        self.now = float(start)

    def time(self) -> float:
        return self.now

    def time_ns(self) -> int:
        return int(self.now * 1e9)


class Network:
    """Routes every outgoing HTTP request: the fake Navidrome, canned provider answers, or a refusal."""

    def __init__(self, navidrome, providers: dict):
        self.navidrome = navidrome
        self.providers = providers
        self.external: list[dict] = []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        if request.url.host == HOST:
            return self.navidrome(request)
        key = f"{request.method} {request.url.host}{request.url.path}"
        self.external.append({"request": key, "query": sorted(request.url.params.multi_items())})
        canned = self.providers.get(key)
        if canned is None:
            raise httpx.ConnectError(f"reference network: no route to {request.url.host}", request=request)
        return httpx.Response(canned.get("status", 200), json=canned.get("json"), headers=canned.get("headers"))


def _install_transport(network: Network) -> None:
    transport = httpx.MockTransport(network)
    for cls in (httpx.Client, httpx.AsyncClient):
        original = cls.__init__

        def patched(self, *args, _original=original, **kwargs):
            # TestClient passes its own ASGI transport; every client the app creates goes to the router.
            kwargs.setdefault("transport", transport)
            kwargs.pop("proxy", None)
            _original(self, *args, **kwargs)

        cls.__init__ = patched

    def denied(*args, **kwargs):
        raise OSError("reference captures never open network connections")

    socket.socket.connect = denied
    socket.socket.connect_ex = denied


def _body(response: httpx.Response):
    kind = response.headers.get("content-type", "")
    raw = response.content
    if response.headers.get("content-encoding") == "gzip" and raw[:2] == b"\x1f\x8b":
        raw = gzip.decompress(raw)
    if kind.startswith("application/json") and raw:
        return {"json": json.loads(raw)}
    if not raw:
        return {"empty": True}
    return {"bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()}


def _raw_body(step: dict) -> bytes | None:
    """A non-JSON request body (an uploaded image), written in the scenario as base64."""
    return base64.b64decode(step["body_b64"]) if "body_b64" in step else None


def _lookup(document, path: str):
    """Minimal ``$.a.b`` reader for saving values between steps; a number indexes a list (``$.items.2.x``)."""
    value = document
    for part in path.removeprefix("$.").split("."):
        value = value[int(part)] if isinstance(value, list) else value[part]
    return value


def _expand(value, variables):
    if isinstance(value, str):
        # A whole "{name}" keeps the saved value's type, so a saved revision is sent as a number.
        if value.startswith("{") and value.endswith("}") and value[1:-1] in variables:
            return variables[value[1:-1]]
        for name, saved in variables.items():
            value = value.replace("{" + name + "}", str(saved))
        return value
    if isinstance(value, list):
        return [_expand(v, variables) for v in value]
    if isinstance(value, dict):
        return {k: _expand(v, variables) for k, v in value.items()}
    return value


def settings(scenario: dict, temp_root: Path) -> dict[str, str]:
    """Administrator settings a scenario needs: the source catalogue and YouTube capabilities."""
    env = {}
    if "sources" in scenario:
        file = temp_root / "sources.json"
        file.write_text(json.dumps(scenario["sources"]))
        env["MUSIC_SOURCES_FILE"] = str(file)
    if "youtube_capabilities" in scenario:
        env["MUSIC_YOUTUBE_CAPABILITIES"] = scenario["youtube_capabilities"]
    return env


def run(scenario_path: Path, keep: Path | None = None, kept: Path | None = None) -> dict:
    """``keep``: where to leave the final data, for the converter (#90). ``kept``: such a folder, to
    start 0.X again on a copy of it instead of on the reference world."""
    scenario = json.loads(scenario_path.read_text())
    temp_root = Path(tempfile.mkdtemp(prefix=guard.TEMP_PREFIX))
    try:
        return _run(scenario, temp_root, keep, kept)
    finally:
        shutil.rmtree(temp_root, ignore_errors=True)


def _run(scenario: dict, temp_root: Path, keep: Path | None, kept: Path | None) -> dict:
    data_dir, music_dir, keys_dir = temp_root / "data", temp_root / "music", temp_root / "keys"
    for folder in (data_dir, music_dir):
        folder.mkdir()
    for key in [k for k in os.environ if k.startswith(("MUSIC_", "REQUIEM_", "NAVIDROME_", "YTDLP_"))]:
        del os.environ[key]
    os.environ.update({
        "REQUIEM_DATA_DIR": str(data_dir), "MUSIC_DIR": str(music_dir), "MUSIC_KEYS_DIR": str(keys_dir),
        "NAVIDROME_URL": f"http://{HOST}", "MUSIC_PUBLIC_ORIGIN": "http://testserver",
        "MUSIC_CACHE_DIR": str(temp_root / "cache"), "REQUIEM_LOW_DIR": str(temp_root / "low"),
    })
    os.environ.update(settings(scenario, temp_root))
    guard.require_reference_environment(ROOT, temp_root)

    clock = Clock(world.EPOCH)
    ids = world.SeededIds(world.SEED)
    time.time, time.time_ns = clock.time, clock.time_ns
    # 0.X reads perf_counter only to report stage timings (imports, Server-Timing): a stopped one makes
    # them 0 on every run, so captures stay byte-for-byte reproducible.
    time.perf_counter = lambda: 0.0
    uuid.uuid4 = ids.uuid4
    secrets.token_bytes = ids.token_bytes

    navidrome = world.navidrome()
    if kept:
        navidrome = pickle.loads((kept / "navidrome").read_bytes())
        navidrome.calls.clear()
        clock.now = float((kept / "clock").read_text())
    network = Network(navidrome, scenario.get("providers", {}))
    _install_transport(network)

    sys.path.insert(0, str(MIDDLEWARE))
    os.chdir(MIDDLEWARE)  # The SPA is mounted from frontend/dist, relative to the server.
    if kept:
        shutil.copytree(kept / "data", data_dir, dirs_exist_ok=True)
        keys_dir.mkdir()
        (keys_dir / "managed").write_text("reference\n")
    else:
        world.seed_data_dir(data_dir, keys_dir, ids)
    if scenario.get("technical_admin"):
        world.add_technical_admin(navidrome, keys_dir)

    import main
    from fastapi.testclient import TestClient

    variables: dict[str, str] = {}
    steps = []
    with TestClient(main.app, base_url="http://testserver", raise_server_exceptions=False) as client:
        previous = state.logical(data_dir, navidrome)
        calls_seen = external_seen = 0
        for step in scenario["steps"]:
            if "tick" in step:
                clock.now += step["tick"]
                steps.append({"id": step["id"], "tick": step["tick"]})
                continue
            if "navidrome" in step:
                navidrome.available = step["navidrome"] == "up"
                steps.append({"id": step["id"], "navidrome": step["navidrome"]})
                continue
            headers = dict(_expand(step.get("headers", {}), variables))
            session = variables.get(step["as"]) if step.get("as") else None
            if step.get("client") == "web":
                headers.setdefault("x-music-client", "web")
                if session:
                    headers["cookie"] = f"music_session={session}"
            elif session:
                headers["x-session-id"] = session
            client.cookies.clear()
            response = client.request(step["method"], _expand(step["path"], variables), headers=headers,
                                      json=_expand(step["json"], variables) if "json" in step else None,
                                      content=_raw_body(step))
            record = {
                "id": step["id"],
                "request": {"method": step["method"], "path": step["path"], "client": step.get("client", "app"),
                            "as": step.get("as")},
                "status": response.status_code,
                "headers": {k: response.headers.get(k) for k in KEPT_HEADERS if k in response.headers},
                "body": _body(response),
            }
            for name, source in step.get("save", {}).items():
                if source == "cookie":
                    variables[name] = response.cookies.get("music_session")
                else:
                    variables[name] = _lookup(record["body"]["json"], source)
            _chained_imports()
            current = state.logical(data_dir, navidrome)
            record["effects"] = {"navidrome": navidrome.calls[calls_seen:], "external": network.external[external_seen:]}
            record["state_changes"] = state.diff(previous, current)
            calls_seen, external_seen, previous = len(navidrome.calls), len(network.external), current
            steps.append(record)
    if keep:
        shutil.copytree(data_dir, keep / "data")
        (keep / "navidrome").write_bytes(pickle.dumps(navidrome))
        (keep / "clock").write_text(str(clock.now))
    return {"format": 1, "scenario": scenario["name"], "backend": "fastapi-0.x", "epoch": world.EPOCH,
            "seed": world.SEED, "steps": steps, "final_state": previous}


def _chained_imports(limit: float = 60) -> None:
    """A batch starts its imports as tasks of the test client's event loop, not before answering:
    wait for them (each one starts the next), so a step records everything it started."""
    import routes.import_playlist as imports
    deadline = time.monotonic() + limit
    while imports._chained and time.monotonic() < deadline:
        time.sleep(0.01)
    if imports._chained:
        raise RuntimeError("a batch import did not finish")


def main(argv: list[str]) -> int:
    """SCENARIO OUT [--keep DIR | --kept DIR]"""
    scenario, out = Path(argv[0]).resolve(), Path(argv[1]).resolve()
    folder = {argv[2]: Path(argv[3]).resolve()} if len(argv) > 2 else {}
    capture = run(scenario, folder.get("--keep"), folder.get("--kept"))
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(capture, indent=1, sort_keys=True, ensure_ascii=False) + "\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

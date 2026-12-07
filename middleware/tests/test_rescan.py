"""Escanear biblioteca: says whether Navidrome finished, is still scanning, or could not scan."""

import httpx
import pytest
from fastapi import HTTPException

from routes import download
from services import navidrome_client as nd


@pytest.fixture
def anyio_backend():
    return "asyncio"


class FakeClock:
    def __init__(self):
        self.t = 0.0

    def __call__(self):
        return self.t

    async def sleep(self, s):
        self.t += s


def navidrome(answers):
    """A fake Navidrome: `answers` maps a verb to a list of scanStatus dicts (one per call), an
    exception to raise, or a Subsonic error dict."""
    calls = []

    def handler(request):
        verb = request.url.path.rsplit("/", 1)[-1]
        calls.append(verb)
        answer = answers[verb]
        if isinstance(answer, Exception):
            raise answer
        if isinstance(answer, dict) and "error" in answer:
            return httpx.Response(200, json={"subsonic-response": {"status": "failed", **answer}})
        status = answer.pop(0) if len(answer) > 1 else answer[0]
        return httpx.Response(200, json={"subsonic-response": {"status": "ok", "scanStatus": status}})

    return calls, httpx.MockTransport(handler)


async def run(transport, clock):
    async with httpx.AsyncClient(transport=transport) as client:
        token = nd._client_scope.set(client)
        try:
            return await nd.rescan_library("ana", "s", "t", clock=clock, sleep=clock.sleep)
        finally:
            nd._client_scope.reset(token)


@pytest.mark.anyio
async def test_done_only_when_navidrome_reports_the_scan_finished():
    calls, transport = navidrome({
        "startScan": [{"scanning": True, "lastScan": "old"}],
        "getScanStatus": [{"scanning": True, "lastScan": "old"}, {"scanning": False, "lastScan": "new"}],
    })
    assert await run(transport, FakeClock()) == "done"
    assert calls == ["startScan", "getScanStatus", "getScanStatus"]


@pytest.mark.anyio
async def test_still_scanning_after_the_wait_is_only_requested():
    clock = FakeClock()
    calls, transport = navidrome({
        "startScan": [{"scanning": True, "lastScan": "old"}],
        "getScanStatus": [{"scanning": True, "lastScan": "old"}],
    })
    assert await run(transport, clock) == "requested"
    assert clock.t >= 8.0
    assert calls.count("getScanStatus") == 32


@pytest.mark.anyio
async def test_a_failed_confirmation_after_acceptance_is_requested_not_an_error():
    _, transport = navidrome({
        "startScan": [{"scanning": True, "lastScan": "old"}],
        "getScanStatus": httpx.ConnectError("down"),
    })
    assert await run(transport, FakeClock()) == "requested"


@pytest.mark.anyio
async def test_unreachable_navidrome_is_an_error():
    _, transport = navidrome({"startScan": httpx.ConnectError("refused")})
    with pytest.raises(nd.ScanError, match="No se pudo conectar con Navidrome"):
        await run(transport, FakeClock())


@pytest.mark.anyio
async def test_a_refused_scan_is_an_error_with_navidrome_reason():
    calls, transport = navidrome({"startScan": {"error": {"code": 50, "message": "User not authorized"}}})
    with pytest.raises(nd.ScanError, match="Navidrome rechazó el escaneo: User not authorized"):
        await run(transport, FakeClock())
    assert calls == ["startScan"]


@pytest.mark.anyio
async def test_route_reports_the_status_and_turns_failures_into_502(monkeypatch):
    sess = {"username": "ana", "salt": "s", "token": "t"}

    async def requested(*args):
        return "requested"

    monkeypatch.setattr(download.navidrome_client, "rescan_library", requested)
    assert await download.rescan(sess) == {"status": "requested"}

    async def refused(*args):
        raise nd.ScanError("Navidrome rechazó el escaneo: User not authorized")

    monkeypatch.setattr(download.navidrome_client, "rescan_library", refused)
    with pytest.raises(HTTPException) as caught:
        await download.rescan(sess)
    assert caught.value.status_code == 502
    assert caught.value.detail == "Navidrome rechazó el escaneo: User not authorized"

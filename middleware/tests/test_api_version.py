"""The API contract the app checks before working with this server."""

from fastapi.testclient import TestClient

import main


def test_version_is_public_and_says_both_numbers():
    client = TestClient(main.app)
    response = client.get("/api/version")
    assert response.status_code == 200
    assert response.json() == {"api": main.API_VERSION, "min_client_api": main.MIN_CLIENT_API}
    assert main.MIN_CLIENT_API <= main.API_VERSION
    assert response.headers["cache-control"] == "private, no-store"

"""The first administrator of a new install (#20): asked by the web and the app before signing in."""
from fastapi import APIRouter, Request, Response

from homelab import accounts
from routes.auth import LoginRequest, login

router = APIRouter(tags=["setup"])


@router.get("/api/setup")
def state():
    return {"needsAdmin": accounts.needs_admin()}


@router.post("/api/setup/admin")
async def create_admin(body: LoginRequest, request: Request, response: Response):
    # The first person to reach a fresh install can do this; the guide says to finish it before publishing it.
    accounts.claim_setup(body.username.strip())
    await accounts.provision(body.username.strip(), body.password, role="admin")
    return await login(LoginRequest(username=body.username.strip(), password=body.password), request, response)

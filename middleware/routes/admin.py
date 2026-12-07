"""Account management for Requiem's administrators (#21). Every operation checks the role on the server."""
from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel, Field

import db
from auth import get_current_session
from homelab import accounts

router = APIRouter(prefix="/api/admin", tags=["admin"])


def administrator(sess: dict = Depends(get_current_session)):
    if not accounts.is_admin(sess.get("user_id")):
        raise HTTPException(403, "only an administrator can manage accounts")
    return sess


class NewAccount(BaseModel):
    username: str = Field(min_length=1, max_length=64, pattern=r"^[\w.-]+$")
    password: str = Field(min_length=8, max_length=256)


class NewPassword(BaseModel):
    password: str = Field(min_length=8, max_length=256)


def existing(username):
    found = accounts.row(username=username)
    if not found or not found["user_id"]:
        raise HTTPException(404, "no such account")
    return found


@router.get("/accounts")
def listing(_: dict = Depends(administrator)):
    return {"accounts": accounts.listing()}


@router.post("/accounts")
async def create(body: NewAccount, _: dict = Depends(administrator)):
    # Sending the same name and password again completes an account left halfway.
    return await accounts.provision(body.username, body.password)


@router.post("/accounts/{username}/retry")
async def retry(username: str, _: dict = Depends(administrator)):
    existing(username)
    await accounts.finish_recommendations(username)
    return accounts.row(username=username)


@router.post("/accounts/{username}/password")
async def reset(username: str, body: NewPassword, _: dict = Depends(administrator)):
    await accounts.set_password(existing(username)["user_id"], body.password)
    return {"ok": True}


@router.post("/accounts/{username}/{state}")
def change_state(username: str, state: str, sess: dict = Depends(administrator)):
    if state not in ("disable", "enable"):
        raise HTTPException(404, "not found")
    account = existing(username)
    if account["user_id"] == sess.get("user_id"):
        raise HTTPException(409, "you cannot disable your own account")
    accounts.set_state(username, "disabled" if state == "disable" else "active")
    if state == "disable":
        db.delete_user_sessions(account["user_id"])   # its music and history stay
    return accounts.row(username=username)

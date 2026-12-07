"""Listen events, kept in Requiem's own history (play_events) for each account. A play is confirmed when it is
saved here; the web and the phone keep retrying with the same event id while offline, and an id already saved
counts once."""
import time
from uuid import UUID

from fastapi import HTTPException
from pydantic import BaseModel, ConfigDict, Field

from homelab import artist_ids, store
from homelab.models import Track


class Listen(BaseModel):
    model_config = ConfigDict(extra="forbid")
    id: UUID
    track: Track
    started_at: int = Field(gt=0)
    listened_seconds: float = Field(ge=0, le=86400)


def validate(event: Listen):
    now = int(time.time())
    duration = event.track.duration
    threshold = min(duration / 2, 240) if duration else 240
    if duration and duration < 30:
        raise HTTPException(422, "track is too short to count")
    if event.listened_seconds < threshold:
        raise HTTPException(422, "listening threshold not reached")
    if event.started_at > now or event.started_at < now - 90 * 86400 or event.listened_seconds > now - event.started_at + 5:
        raise HTTPException(422, "invalid listening times")


def accept(user, event: Listen, canonical=None):
    validate(event)
    from homelab.discovery_profile import fixture_reference
    if fixture_reference(canonical or event.track):
        return {"accepted": True, "duplicate": False, "ignored": "laboratory_reference"}
    now = int(time.time())
    payload = event.model_dump_json()
    with store.connection(write=True) as c:
        previous = c.execute("SELECT payload FROM play_events WHERE owner=? AND id=?", (user, str(event.id))).fetchone()
        if previous:
            if previous[0] != payload:
                raise HTTPException(409, "event id already used with different content")
            return {"accepted": True, "duplicate": True}
        resolved = event.model_copy(update={"track": canonical}).model_dump_json() if canonical else None
        c.execute("INSERT INTO play_events(owner,id,payload,created,canonical) VALUES (?,?,?,?,?)", (user, str(event.id), payload, now, resolved))
        artist_ids.remember(c, user, (canonical or event.track).model_dump(mode="json"))
    return {"accepted": True, "duplicate": False}

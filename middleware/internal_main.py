"""Aurral read-only adapter. Separate listener: NEVER publish port 8001.

The random URL grants only a user's top artists, not sessions or write access.
Access logging is disabled on this listener. It is reachable from private service
networks only. Possession of another user's URL grants that limited read scope.
"""
import time
from typing import Literal

from fastapi import FastAPI, Query

from homelab import discovery_profile, listening_stats
from homelab.integrations import bridge_owner

app = FastAPI(docs_url=None, redoc_url=None, openapi_url=None)


# Aurral reads a Koito-compatible history at this path (backend/services/koitoClient.ts, v2.13.0): the account's
# artists by plays, from Requiem's own history.
@app.get("/history/{capability}/apis/web/v1/top/artists")
async def artists(capability: str, period: Literal["week", "month", "year", "all_time"] = "month",
                  page: int = Query(default=1, ge=1, le=2), limit: int = Query(default=50, ge=1, le=50)):
    user = bridge_owner(capability)
    return discovery_profile.cached_ranking(user, listening_stats.top_artists(user, period, page, limit, int(time.time())))

"""Inventory of every 0.X surface a 1.0 backend must keep, change or retire (#74).

    python -m harness.inventory          # rewrite routes.json and ROUTES.md
    python -m harness.inventory --check  # fail if they are out of date

Operations come from the FastAPI application itself, consumers from the API
paths written in the web, Android and iOS sources, and decisions from the table
below. Each decision names the 1.0 issue that owns the route.
"""
from __future__ import annotations

import fnmatch
import json
import os
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
ROOT = HERE.parents[1]
MIDDLEWARE = ROOT / "middleware"
CLIENTS = {
    "web": (MIDDLEWARE / "frontend" / "src", (".js", ".svelte", ".ts")),
    "android": (ROOT / "android" / "app" / "src" / "main", (".kt", ".java")),
    "ios": (ROOT / "ios" / "Sources", (".swift",)),
}

# (method glob, path glob, decision, issue, note). The first match wins.
DECISIONS = [
    ("GET", "/health", "keep", "#75", "Liveness without external services or Python."),
    ("GET", "/api/version", "keep", "#75", "Contract versions; raise API_VERSION when 1.0 changes shapes."),
    ("GET", "/api/stats", "change", "#75", "Separate host and cgroup metrics; drop process details of FastAPI."),
    ("*", "/api/login", "keep", "#77", ""),
    ("*", "/api/logout", "keep", "#77", ""),
    ("GET", "/api/me", "keep", "#77", ""),
    ("*", "/api/setup*", "keep", "#77", "Two concurrent first-admin requests must still yield one administrator."),
    ("*", "/api/admin/accounts*", "change", "#77", "Same account actions; provisioning no longer creates Aurral users."),
    ("*", "/api/oidc/*", "keep", "#77", "Issuer+subject links and one-use tickets."),
    ("*", "/api/integrations/aurral", "retire", "#54", "Aurral is removed in 1.0."),
    ("*", "/api/discover*", "retire", "#54", "Aurral flows and profile; replaced by the Rust engine (#87, #88)."),
    ("GET", "/api/sources", "keep", "#78", "Catalogue of authorised public tracks (sources.json)."),
    ("*", "/api/sources/*", "keep", "#78", "Per-source capabilities and saving."),
    ("POST", "/api/home/continue", "change", "#63", "Continuation is requested by the Core from the first song, in versioned batches (#61)."),
    ("*", "/api/home/releases*", "change", "#89", "Calendar without Deezer."),
    ("*", "/api/home/*", "change", "#88", "Generated lists come from the Rust engine (#87); saved lists stay independent."),
    ("*", "/api/listening/*", "keep", "#80", "One play per event id and account."),
    ("*", "/api/search", "keep", "#82", ""),
    ("*", "/api/search/artists", "keep", "#82", ""),
    ("*", "/api/artist/*", "keep", "#82", ""),
    ("*", "/api/album/*", "keep", "#82", ""),
    ("POST", "/api/rescan", "keep", "#78", ""),
    ("*", "/api/download", "keep", "#85", ""),
    ("*", "/api/status/*", "keep", "#85", ""),
    ("*", "/api/jobs/*", "keep", "#85", ""),
    ("*", "/api/downloads*", "keep", "#85", ""),
    ("*", "/api/library/{subpath:path}", "keep", "#78", "Subsonic proxy with a verb allowlist; see library_verbs."),
    ("*", "/api/recent-playlists", "keep", "#79", ""),
    ("*", "/api/track-preferences", "keep", "#78", "Favourites and ratings of external tracks; signals for #87."),
    ("POST", "/api/stream/preparar", "change", "#83", "Prepare in adaptive batches of 3, 5 or 10 resolved URLs."),
    ("GET", "/api/stream/*", "keep", "#83", "Ranges, variants and revocation checks."),
    ("*", "/api/preview/*", "keep", "#83", ""),
    ("*", "/api/external/*", "keep", "#83", "Authorised HTTP sources and their cache (#84)."),
    ("DELETE", "/api/track/*", "keep", "#78", "Shared-song protection stays while #44 is open."),
    ("*", "/api/import*", "keep", "#85", ""),
    ("*", "/api/manual-inbox*", "keep", "#85", ""),
    ("*", "/api/mixed-playlists*", "keep", "#79", ""),
    ("*", "/api/playlists/*", "keep", "#79", ""),
    ("*", "/api/playlist-covers/*", "keep", "#79", ""),
]

OTHER_SURFACES = [
    {"surface": "static", "path": "/", "decision": "keep", "issue": "#75",
     "note": "Svelte build (and the WASM Core in 1.0) with no-cache for .js/.css/.html and the CSP of main.py."},
    {"surface": "framework-docs", "path": "/openapi.json /docs /docs/oauth2-redirect /redoc", "decision": "retire",
     "issue": "#75", "note": "FastAPI's own pages, unauthenticated and used by no client; 1.0 publishes its contract as files."},
    {"surface": "private-listener", "path": "GET /history/{capability}/apis/web/v1/top/artists (port 8001)",
     "decision": "retire", "issue": "#54", "note": "Koito-shaped history read by Aurral only."},
    {"surface": "metadata-gateway", "path": "CONNECT proxy (port 8002, homelab/metadata_proxy.py)", "decision": "retire",
     "issue": "#54", "note": "Outbound allowlist for Aurral; 1.0 providers use the server's own HTTP clients (#86)."},
]

# Callers outside the three clients: the container healthcheck, release tools and the identity provider.
EXTRA_CONSUMERS = {
    ("GET", "/health"): {"infrastructure": ["compose.yaml (healthcheck)", "tools/release/smoke.py"]},
    ("GET", "/api/oidc/callback"): {"infrastructure": ["identity provider redirect (services/oidc.py)"]},
}

# Plugins Svelte calls through Capacitor on Android. In 1.0 they become Tauri commands under the #61 contract.
BRIDGE_PLUGINS = ROOT / "android" / "app" / "src" / "main" / "java"


def _walk_routes():
    sys.path.insert(0, str(MIDDLEWARE))
    cwd = os.getcwd()
    os.chdir(MIDDLEWARE)
    try:
        import main
        from fastapi.routing import APIRoute
    finally:
        os.chdir(cwd)

    def walk(routes):
        for route in routes:
            if type(route).__name__ == "_IncludedRouter":
                yield from walk(route.original_router.routes)
            elif isinstance(route, APIRoute):
                yield route

    openapi_paths = main.app.openapi()["paths"]
    for route in walk(main.app.routes):
        for method in sorted(route.methods):
            yield {"method": method, "path": route.path, "module": route.endpoint.__module__,
                   "function": route.endpoint.__name__,
                   "in_openapi": method.lower() in openapi_paths.get(route.path.replace(":path", ""), {})}


def _client_paths() -> dict[str, dict[str, set[str]]]:
    """Every /api/... string in a client, as a segment list with placeholders for interpolations."""
    found: dict[str, dict[str, set[str]]] = {}
    # Kotlin writes "$server/api/…", JavaScript `${base}/api/…`: an interpolated origin may come first.
    literal = re.compile(r"""['"`](?:\$\{[^}]*\}|\$\w+)?(/api/[^'"`\s]*|/health)(?=['"`?\s])""")
    for client, (folder, suffixes) in CLIENTS.items():
        found[client] = {}
        for file in sorted(folder.rglob("*")):
            if file.suffix not in suffixes or "node_modules" in file.parts:
                continue
            for raw in literal.findall(file.read_text(errors="ignore")):
                path = re.sub(r"\$\{[^}]*\}|\{[^}]*\}|\$[A-Za-z_]\w*", "{}", raw).split("?")[0].rstrip("/")
                found[client].setdefault(path, set()).add(str(file.relative_to(ROOT)))
    return found


def _matches(route_path: str, client_path: str) -> bool:
    route = route_path.strip("/").split("/")
    client = client_path.strip("/").split("/")
    if route[-1] == "{subpath:path}":
        return client[: len(route) - 1] == route[:-1] and len(client) >= len(route)
    if len(route) != len(client):
        return False
    for r, c in zip(route, client, strict=True):
        if r.startswith("{"):
            continue
        if r != c:
            return False
    return True


def _library_verbs() -> dict[str, list[str]]:
    verbs: dict[str, set[str]] = {}
    patterns = {
        "web": [re.compile(r"library\(\s*['\"`]([A-Za-z0-9.]+)"), re.compile(r"library\(\s*\w+\s*\?\s*'(\w+)'\s*:\s*'(\w+)'"),
                re.compile(r"/api/library/([A-Za-z][A-Za-z0-9.]+)")],
        "android": [re.compile(r"getLibrary\(\s*\"([A-Za-z0-9.]+)\""), re.compile(r"/api/library/([A-Za-z][A-Za-z0-9.]+)"),
                    re.compile(r"getAlbumPage\(\s*\"([A-Za-z0-9.]+)\"")],
    }
    for client in ("web", "android"):
        folder, suffixes = CLIENTS[client]
        for file in folder.rglob("*"):
            if file.suffix not in suffixes or "node_modules" in file.parts:
                continue
            text = file.read_text(errors="ignore")
            for pattern in patterns[client]:
                for match in pattern.findall(text):
                    for verb in (match if isinstance(match, tuple) else (match,)):
                        verbs.setdefault(verb.split(".")[0], set()).add(client)
    return {verb: sorted(clients) for verb, clients in sorted(verbs.items())}


def _bridge_commands() -> list[dict]:
    commands = []
    for file in sorted(BRIDGE_PLUGINS.rglob("*.kt")):
        text = file.read_text()
        name = re.search(r'@CapacitorPlugin\(\s*name\s*=\s*"(\w+)"', text)
        if not name:
            continue
        methods = re.findall(r"@PluginMethod[^\n]*?\n?\s*(?:override\s+)?fun\s+(\w+)", text)
        commands.append({"plugin": name.group(1), "file": str(file.relative_to(ROOT)), "methods": sorted(methods),
                         "decision": "change", "issue": "#61 #64 #67",
                         "note": "Becomes Tauri commands and events under the playback contract."})
    return commands


def build() -> dict:
    clients = _client_paths()
    operations = []
    for op in _walk_routes():
        decision = next(d for d in DECISIONS if fnmatch.fnmatchcase(op["method"], d[0])
                        and fnmatch.fnmatchcase(op["path"], d[1]))
        consumers = {client: sorted({f for path, files in paths.items() if _matches(op["path"], path) for f in files})
                     for client, paths in clients.items()}
        consumers.update(EXTRA_CONSUMERS.get((op["method"], op["path"]), {}))
        operations.append({**op, "decision": decision[2], "issue": decision[3], "note": decision[4],
                           "consumers": {k: v for k, v in consumers.items() if v}})
    unmatched = {client: sorted(p for p in paths if not any(_matches(o["path"], p) for o in operations))
                 for client, paths in clients.items()}
    counts = {"operations": len(operations), "paths": len({o["path"] for o in operations}),
              "openapi_operations": sum(o["in_openapi"] for o in operations)}
    for key in ("keep", "change", "retire"):
        counts[key] = sum(o["decision"] == key for o in operations)
    counts["without_consumer"] = sum(not o["consumers"] for o in operations)
    return {"format": 1, "reference": "5912539", "counts": counts, "operations": operations,
            "other_surfaces": OTHER_SURFACES, "library_verbs": _library_verbs(),
            "bridge_commands": _bridge_commands(), "client_paths_without_route": unmatched}


def markdown(data: dict) -> str:
    c = data["counts"]
    lines = ["# 0.X route inventory", "",
             ("Generated by `python -m harness.inventory` from the FastAPI app at the reference revision "
             f"`{data['reference']}` (#74). Do not edit by hand: change `DECISIONS` in `harness/inventory.py`."), "",
             (f"{c['operations']} operations on {c['paths']} paths ({c['openapi_operations']} in OpenAPI): "
             f"{c['keep']} keep, {c['change']} change, {c['retire']} retire. "
             f"{c['without_consumer']} have no consumer found in the web, Android or iOS sources."), "",
             "| Method | Path | Decision | Issue | Consumers | Note |", "| --- | --- | --- | --- | --- | --- |"]
    for o in data["operations"]:
        who = ", ".join(sorted(o["consumers"])) or "none found"
        lines.append(f"| {o['method']} | `{o['path']}` | {o['decision']} | {o['issue']} | {who} | {o['note']} |")
    lines += ["", "## Other surfaces", "", "| Surface | Path | Decision | Issue | Note |", "| --- | --- | --- | --- | --- |"]
    for s in data["other_surfaces"]:
        lines.append(f"| {s['surface']} | {s['path']} | {s['decision']} | {s['issue']} | {s['note']} |")
    lines += ["", "## Subsonic verbs through `/api/library/{subpath}`", "",
              "The 1.0 proxy must allow at least these verbs (`stream` and `download` stay refused).", "",
              "| Verb | Clients |", "| --- | --- |"]
    lines += [f"| `{verb}` | {', '.join(clients)} |" for verb, clients in data["library_verbs"].items()]
    lines += ["", "## Capacitor bridge commands", ""]
    for b in data["bridge_commands"]:
        lines.append(f"- **{b['plugin']}** ({b['issue']}): " + ", ".join(f"`{m}`" for m in b["methods"]))
    stray = {k: v for k, v in data["client_paths_without_route"].items() if v}
    if stray:
        lines += ["", "## Client paths with no 0.X route", "",
                  "Dead code or a removed route; check before porting the client."]
        for client, paths in stray.items():
            lines.append(f"- {client}: " + ", ".join(f"`{p}`" for p in paths))
    return "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    data = build()
    outputs = {HERE / "routes.json": json.dumps(data, indent=1, ensure_ascii=False) + "\n",
               HERE / "ROUTES.md": markdown(data)}
    if "--check" in argv:
        stale = [p.name for p, text in outputs.items() if not p.exists() or p.read_text() != text]
        if stale:
            print("out of date: " + ", ".join(stale) + " (run python -m harness.inventory)")
            return 1
        return 0
    for path, text in outputs.items():
        path.write_text(text)
    print(json.dumps(data["counts"]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

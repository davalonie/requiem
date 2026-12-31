# Reference behaviour of 0.X

Frozen behaviour of Requiem 0.X at revision `5912539` (#74). The Rust backend (#75 onward) is
compared against it for the whole migration, and every deliberate change is recorded.

| File | Content |
| --- | --- |
| `routes.json`, `ROUTES.md` | Generated inventory: 102 operations on 90 paths, plus static files, FastAPI's own pages, the private 8001 listener, the 8002 gateway, Subsonic verbs and Android bridge commands. Each entry has a keep, change or retire decision, the owning issue and its consumers. |
| `DATA-MAP.md` | The 27 tables, their owner keys and class (fact, job, cache, secret, Aurral) and what 1.0 does with each one. |
| `scenarios/*.json` | Requests replayed against a fictitious installation. |
| `captures/0.x/*.json` | What 0.X answered: status, contract headers, body, calls to Navidrome and providers, and logical state changes. |
| `normalization.json` | The only fields allowed to differ between two backends (random session ids, created ids). |
| `differences.json` | Deliberate 0.X → 1.0 differences, each with its issue. |
| `test_conversion.py` | What 0.X leaves after each scenario, converted by `requiem-convert` and asked the same questions on both sides (#90). |
| `harness/` | Fake Navidrome, fictitious world, capture, comparator, guard, inventory and the Rust replay (`rust.py`). |

## The fictitious installation

`harness/world.py` builds it from fixed constants: the clock starts at 2026-12-01 12:00 UTC
and identifiers come from seed 59074.

- **ana**: veteran administrator with 40 plays over 60 days, a mixed playlist holding the same
  song at two positions, a favourite external track, a completed download and one left
  half-done by the previous process.
- **bruno**: new account in another library.
- **carla**: linked through OIDC.
- **dora**: disabled by an administrator.
- **Two libraries**: one recording is linked into both (#18), and one library holds the same
  song twice.
- **Fake Navidrome**: checks Subsonic tokens, confines each user to their libraries, honours
  byte ranges and records every call. Other hosts are unreachable unless a scenario supplies a
  canned provider answer.

The fake's choices (for example, `createPlaylist` silently skips a song from another library)
model what Requiem relies on. Most have not been verified against Navidrome itself. One is
known to differ: Navidrome 0.64.2 answers `ok` to `star` on a song outside the person's
libraries, where the fake answers 70. The star never appears in that person's `getStarred2`
(`tools/lab/library_lab.py`), so no data leaks, but a client cannot rely on the refusal.

## Commands

From this folder, with the repository's Python 3.12 environment:

```sh
../../.venv/bin/python -m pytest -q .               # reproducibility, comparator and guard tests
../../.venv/bin/python -m harness.refresh [name]    # recapture 0.X after an intended change
../../.venv/bin/python -m harness.compare A.json B.json
../../.venv/bin/python -m harness.inventory [--check]
```

### Replaying against the Rust server

`harness/rust.py` runs the same scenarios against the built `requiem-server`, a loopback child
process with a temporary data folder, behind the same fake Navidrome served over loopback HTTP:

```sh
cargo build --locked -p requiem-server
REQUIEM_SERVER_BINARY=../../target/debug/requiem-server ../../.venv/bin/python -m pytest -q test_rust_differential.py test_conversion.py
../../.venv/bin/python -m harness.rust scenarios/preferences.json /tmp/out.json --binary ../../target/debug/requiem-server
```

- **World.** 0.X's own code writes the fictitious installation (`python -m harness.world DIR`) and
  `requiem-convert`, built beside the server, turns it into the 1.0 folder (#90). The 0.X world shares one
  library between several people, which a managed 1.0 installation refuses (#77), so the run
  uses an external Navidrome.
- **Converted data.** `test_conversion.py` keeps what 0.X has after a scenario (`harness.capture
  --keep`), converts it, and compares a 0.X started again on that folder (`--kept`) with a 1.0 on the
  converted one. The calls to Navidrome are left out: each scenario already compares them.
- **Time.** `libfaketime` (`apt install faketime`, or `REQUIEM_FAKETIME_LIB`) stops the
  server's wall clock at the reference epoch, as 0.X's frozen clock, and a `tick` step moves it
  forward. It has to be the build for threaded programs, `libfaketimeMT.so.1`: the plain one sometimes
  gives the server the real time. The binary itself has no test clock.
- **Pending.** A step on a route the server does not serve yet is not sent. The capture
  records it as `pending` with its owning issue, and the comparator lists it without failing.
  The final state is compared only when no step is pending, and without the collections
  `state.PENDING_V1` still assigns to a later issue. Adding a route to `rust.PORTED` turns its
  steps into real comparisons.
- **State.** `state.logical_v1` reads the same logical collections from the 1.0 schema.

`ROUTES.md` counts a route as used by Android when the path appears in the Kotlin sources. Most
are paths the `request` order of the bridge forwards for Svelte. Ten of the 27 Retrofit methods
left from the Compose UI are no longer called.

## Rules

- Captures only run against a backend the harness starts, with a temporary data folder and the
  fake Navidrome (`harness/guard.py`). A repository `.env`, a real music folder, a real
  Navidrome or a non-loopback server stops the run before anything is written.
- A comparison fails on any undeclared difference. Making it pass means fixing the backend,
  declaring a volatile field with its reason, or recording a deliberate difference with its
  issue.
- Captures compare the logical state of `harness/state.py`, never tables, so the 1.0 schema
  can change (#76) without hiding a wrong owner or a duplicated play.
- 1.0 names jobs with UUIDs. The converter derives one from each of the world's readable job ids
  (`dl-half`, `dl-done`; `ALIASES` in `harness/rust.py`); the replay sends the UUID and names the
  world id again before comparing. Nothing else is translated.

## Coverage so far

Against Rust (#85): every scenario passes with its declared differences. All but audio (#83)
and jobs compare in full, including the final state of accounts, sessions, OIDC links,
preferences, recent playlists, listens, mixed playlists, downloads, imports and the manual
inbox.
- 0.X's test client ran an import before answering; 1.0 runs it after. The replay waits until
  no import is running before recording a step (`settle` in `harness/rust.py`), so the
  Navidrome calls an import makes are recorded with the step that started it.
- The capture stops `time.perf_counter`, which 0.X read only to report stage timings, so the
  timings are 0 and captures stay byte-for-byte reproducible.

Ten scenarios cover playlist imports from a file (choices, omissions, recovery into an
existing playlist, deletion and refusals), sessions and sign-in, listening history and its time zones, audio ranges,
Navidrome playlist edits, membership, covers, recent playlists and export, mixed and
Navidrome playlists, preferences, recovery of interrupted downloads, and the library proxy
with covers, the performer index, the source catalogue and the scan. A step may send a non-JSON body (an image) as `body_b64`. A scenario may declare
the source catalogue (`sources`), `youtube_capabilities` and `technical_admin` (the installer's
Navidrome administrator). Saving a source and removing a track touch real files and are
covered by the server's library tests and the Navidrome lab. `refusals` asks the routes that reach a provider or
someone else's data what they answer to nobody, to another person and to a wrong request.

Without a scenario, and why:

- **Accounts, first start and Authentik.** The reference world runs against an external Navidrome
  in 1.0, where nobody administers Requiem. The server's access tests cover a managed one, and
  Authentik was tried with a real server ([authentik.md](../../docs/authentik.md)).
- **What YouTube answers** to a search, an artist, a download or a preview. The helper's tests and
  the live checks of [server.md](../../docs/multiplatform/server.md) cover it.

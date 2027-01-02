# Browser plan

[Plan index](README.md) · [#68](https://github.com/davalonie/requiem/issues/68) · Svelte [#65](https://github.com/davalonie/requiem/issues/65) · Lead: davalonie

The browser plays through Requiem Core compiled to WebAssembly. Core decides the queue, its
order and every change of song, with the same rules as the native tests. JavaScript keeps the
HTMLAudioElement, Media Session, requests and browser storage. The Android build does not bundle
the module: its playback service calls [the same Core](android.md#the-session).

## Pieces

| File under `frontend/src/lib/` | Role |
| --- | --- |
| `playback/core.js` | Loads the module once. A failed load is tried again at the next press. |
| `playback/host.js` | The session: builds commands, runs Core's actions, answers suggestion requests and keeps the session per account. It chooses no song. |
| `playback/audioEngine.js` | The player adapter: runs `load`, `preview`, `play`, `pause`, `seek` and `stop` on one audio element. It reports what the element did, naming the load. |
| `playback/tracks.js` | Queue tracks in the contract's form. Art, likes and the list a track came from stay in the host. |
| `stores/playerStore.js` | Same exports and stores as before. The Android branches are unchanged; the browser branches call the host. |

`continuation.js` and `stepTarget.js` repeated Core's decisions in JavaScript and were removed.
That was done once the shared examples gave the same results through the browser's module
(`frontend/tests/coreContracts.test.js`).

## Build

- `frontend/scripts/build-core.sh` builds `requiem-wasm` and runs `wasm-bindgen --target web`
  into `playback/pkg`, which is not committed.
  - Vite runs it at every build and dev start, except in the `android` and `tauri` modes.
  - `npm test` runs it first.
  - It refuses a `wasm-bindgen` that differs from Cargo.lock's. `tools/preparar-entorno.sh`
    installs the right one.
- The module gets a hashed name in the build, so a page always loads the module of its own
  commit. Measured: 632 KB, 169 KB gzip.
- **CI.** The web checks install the pinned toolchain and that `wasm-bindgen`. A change in
  `crates/` now also runs the web checks.
- **Docker.** The image builds the module in a Rust stage, and the web stage takes it with
  `REQUIEM_CORE_PREBUILT=1`. That stage has neither Rust nor bash. Built locally up to the web
  stage (`--target assets`) on 21-12-2026.

## Behaviour

- **The queue survives a reload.** It is kept per account under `music:playback:<account>`,
  together with the details the interface draws, and comes back paused at the same second.
  - 0.X's `music:last-track` becomes a one-song paused queue, once.
  - A damaged saved session starts empty.
  - Another account on the same browser starts its own session and never sees this one.
  - Signing out from Settings forgets the queue, as 0.X did.
  - Without room in the browser the music goes on, with one message.
- **Media Session controls** name the song they saw (`expectedCurrent`). A press racing the
  end of a song never advances twice.
- **Previews** keep 0.X's screen:
  - ten seconds from the middle of the song;
  - then paused, with Repeat and Back;
  - Back returns to the queue paused at the same second.
  
  The adapter clips and pauses the preview. Core hears only the start and Back.
- **A dropped connection** reconnects at the same second, after 1.5 s and 4 s, inside one load.
  After that the song is reported failed. Core moves to the next song, and the message says so.
- **Suggestions.** Core asks for them when fewer than two songs remain. The host sends them to
  `/api/home/continue` in 0.X's shape. Suggestions skipped in a quick run of skips are not
  offered again.

### Differences from the 0.X web

Android's rules, as decided in #63:

- **Add to queue** goes after the songs picked by hand, not at the end of the list.
- **Shuffle** keeps the song playing and the hand-picked songs first. Ajustes chooses between
  «Clásico» and «Inteligente» ([spacing](core.md)) on each device. The button stays on or off.
- **The queue panel** shows the play order with shuffle on, and marks hand-picked songs, as on
  the phone.
- **Songs already heard** cannot be dragged.
- **Suggestions arrive before the queue ends.** 0.X waited for its natural end. Next on the
  last song waits for them.
- **An unavailable song** is skipped instead of stopping playback.

## Saving into playlists

*Guardar en una playlist* (`SaveSheet.svelte`, `saveSong.js`, `saveQueue.js`) is the same in the web, Android and
Linux. A tick changes when it is touched and is sent behind, so the menu can be closed at once.

- **What is kept** is how each song must end up in each playlist («in» or «out»), per account, under
  `requiem:por-guardar:<account>` in the browser's storage. Sending it twice changes nothing. It is tried again after
  2, 5, 10, 30, 60, 120 and 300 s, when the connection is back and when Requiem is opened again.
- **A refusal for good** (404, 403, 400, a failed download) takes the tick off and says why, in its row or in a notice
  when the menu is closed. *Reintentar* is offered when asking again can help.
- **A song of YouTube** is downloaded first. Its download is followed by its job, also after a reload.
- **A new playlist** has an id of its own until the server gives it one. If the answer is lost, an empty playlist with
  that name that was not there before is the one. `requiemAttempt` stops the browser's own second try
  ([server.md](server.md)), and a lock stops a second tab where the page has HTTPS.
- **On Android** this is above the native side: what that answers by itself counts as sent.

`tools/lab/save_sheet_lab.py` runs all of it in Chromium and WebKit with a real Navidrome, behind a proxy that
cuts the connection and loses answers.

## Verified in a real browser

On 21-12-2026 with Playwright 1.65, in its Chromium headless shell 1254 and in WebKit 27.2,
against the Rust server (debug build) and the Navidrome 0.64.2 lab, `ana` and `bea`. Both
engines gave the same results:

- an album plays, and Media Session shows its title;
- the system's Next moves one song, and two presses in a row move exactly two;
- Previous in the first three seconds goes to the song before;
- a song that ends moves to the next one;
- a reload brings back the queue paused at the same second, and Play resumes there;
- another account on the same browser sees nothing of `ana`'s queue, which comes back when
  `ana` signs in again;
- a module that failed to load shows the message, and the next Play loads it and plays;
- Next at the start of the album's last song:
  - with the suggestions already there, it plays the first at once;
  - with an answer 4 s late (simulated in the page), the song kept playing, and the first
    suggestion started once when the answer came.

Notes from the run:

- Each song is read once in both engines: the server logged one read per song in 14 WebKit
  runs. Playwright lists two requests for each WebKit song: a provisional one with status 0
  and then the real one. The page sets `src` once per song and never calls `load()`.
- The first WebKit run, just after its system libraries were installed, found no Media
  Session handlers. It did not happen again in 13 runs, 3 of them against a freshly started
  server. The page registers the handlers as soon as there is a session, without waiting for
  the Core module.
- Covers and audio failed with 403 until the server accepted the cookie alone for media reads
  ([accounts](accounts.md)).

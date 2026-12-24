# Shared contract examples

Fixtures for the playback contract of [#61](https://github.com/davalonie/requiem/issues/61). The types are
in `crates/requiem-contract` and the rules in `crates/requiem-core`. Desktop, iOS, Android and the browser
replay these files to check that their binding and adapter agree with Core.

## Message flow

```text
Svelte / headset / car ──Command──▶ session ──Input──▶ Requiem Core ──Action──▶ player adapter
                                       ▲                                              │
                                       └──────────────── PlayerEvent ◀───────────────┘
server ──SuggestionBatch──▶ session            session ──Snapshot / Ack──▶ Svelte
```

- **Command** (`play`, `next`, `replaceQueue`, `enqueue`, `setShuffle`, …) carries `commandId` and
  `origin`. A retried delivery returns `duplicate` and changes nothing. A queue edit with a stale
  `baseRevision` is rejected with `staleRevision`. `next` and `previous` accept `expectedCurrent`:
  when playback already left that entry, the answer is `alreadySatisfied` and nothing advances again.
- **Action** (`load`, `preload`, `cancelPreload`, `play`, `pause`, `seek`, `stop`,
  `requestSuggestions`, `reportSkips`, `nowPlaying`, `reportListen`): the adapter executes them in order. A `load` whose `loadId`
  equals a pending `preload` means *switch to that prepared buffer*.
- **PlayerEvent** (`ready`, `playing`, `paused`, `buffering`, `progress`, `ended`, `transitioned`,
  `interrupted`, `error`): confirms what the engine really did. Core ignores events of any `loadId`
  other than the current load. That is how a late `ended` is discarded.
- **SuggestionBatch** echoes the `requestId`, `account`, `queueGeneration` and `context` of its
  request. A batch for a replaced queue, another account or another context is counted in
  `continuation.discardedBatches` and changes nothing.
- **Snapshot** is everything a returning interface or a restarted process needs. Positions and
  durations are integer milliseconds. Identifiers are opaque and never carry credentials. Errors
  are stable codes (`sourceUnavailable`, `staleRevision`, …) with the affected entry and
  `retryable`; Svelte writes the text.

## Files

`playback/*.json` share one format:

```json
{
  "name": "single-song-next-at-start",
  "contractVersion": 1,
  "config": {"sessionId": "s1", "account": "acct-7f3a", "seed": 59, "capabilities": {}, "rules": {}},
  "steps": [{"note": "…", "input": {"input": "command", "envelope": {}}, "expect": {"actions": [], "ack": {}, "revision": 1}}],
  "finalSnapshot": {}
}
```

Feed each `input` to a session built from `config` and compare its output with `expect`, then the
final snapshot. A step with `"restart": true` instead round-trips the saved JSON through
`save` and `restore` and compares the resulting snapshot with `expectSnapshot`. Steps noted *player confirms* are the simulated player's answers
(`requiem_core::sim::SimPlayer`), written out so that no player is needed to replay them.

| File | What it shows |
| --- | --- |
| `headset-next-late-ended` | The example of `docs/multiplatform/platform-contract.md`: one headset Next, a late `ended` of the old load is ignored, `b` plays once. |
| `single-song-next-at-start` | A one-song queue asks for continuation at once. Next at second zero waits and plays the first suggestion when it arrives. |
| `late-batch-after-replace` | An answer for a replaced queue is discarded without changing the revision. |
| `manual-shuffle-headset-next` | The first shared scenario of #59: X and Y added by hand stay first after shuffle. A headset Next and a gapless transition each advance once. |
| `load-error-retry-skip` | A retryable load error is retried once with a new load id, then the entry is skipped and the error kept. |
| `smart-manual-restore` | Start in the middle, keep hand-picked priority, undo Play next, restart at 4500 ms and advance to X. |
| `preview-shuffle-move` | Shuffle during a preview, resume, move a song and recover list order. |
| `append-and-exclude` | Start with an empty queue, append before suggestions, remove a suggestion, refill and disable continuation. |
| `hand-picked-any-moment` | Songs queued while a hand-picked one plays, after the run ends and while shuffled. The pending ones follow the first song of a new list. |
| `quick-skips-account-change` | Five quick skips give one report. A change of account empties the queue, drops the pending report and discards the late batch. |
| `listens-through-interruptions` | Jumps, a preview and a restart neither add listening time nor lose it. A song counts once at half its length, and each round of a repeated song is another listen. |
| `long-session-refills` | Four refills of a one-song queue with a restart in between. Old played suggestions leave and the person's song stays. |

`listens/delivery.json` lists the server's answers to a listen and what each client does with it:
confirm it, set it aside or keep it for later. Core and the web replay it.

`offline/choices.json` gives a network, a setting and the copies on the device, and the copy that must
play. Core and the web, through WebAssembly, replay it.

### Where each Android rule went

The Kotlin tests stay until Android uses Core (#67). Each one already has its shared example or
native test (`crates/requiem-core/tests/session.rs`):

| Kotlin test | In Core |
| --- | --- |
| `HandPickedQueueTest` | `hand-picked-any-moment`, `manual-shuffle-headset-next`, `smart-manual-restore`; `append-and-exclude` for the end of the list; `preview-shuffle-move` for moving while shuffled |
| `ShuffleOrdersTest` | `smart-manual-restore` (start in the middle, every other entry once) and `preview-shuffle-move` (shuffle during a preview). Core refuses a starting index outside the list, where Kotlin clamped it |
| `PlayNextOrderTest` | `smart-manual-restore`; `append-and-exclude` for the empty queue |
| `VariantsTest`, `DataSavingPlaybackTest`, `OfflineSkipTest`, `OfflineProgressMathTest` | `offline/choices.json` and `crates/requiem-core/tests/offline.rs` |
| `ListeningClockTest`, `ScrobbleTrackerTest` | `listens-through-interruptions` and `crates/requiem-core/tests/listens.rs` |
| `DurableListenQueueTest` | The outbox tests of `listens.rs`, and `listens/delivery.json` for the server's answers |
| `SavedQueueTest` | `smart-manual-restore` and `long-session-refills` for the restart; `a_corrupt_saved_state_is_refused` and `restore_rejects_inconsistent_priority_identity_and_counter_data` for bad data. The adapter converts the queue saved by 0.X |

## Run in WebAssembly

`npm test` in `frontend` replays every example through the module the browser loads
(`frontend/tests/coreContracts.test.js`). To replay them with the Node target instead:

Use Node.js and the `wasm-bindgen` CLI matching the version of `wasm-bindgen` in Cargo.lock.
From the repository root run

```sh
cargo build -p requiem-wasm --target wasm32-unknown-unknown --release --locked
wasm-bindgen --target nodejs --out-dir target/wasm-test target/wasm32-unknown-unknown/release/requiem_wasm.wasm
node tests/contracts/replay-wasm.cjs target/wasm-test/requiem_wasm.js
```

## Regenerating

The files come from `crates/requiem-core/tests/contract_fixtures.rs`. After an intended change of Core
or of the contract:

```sh
REQUIEM_BLESS=1 cargo test -p requiem-core --test contract_fixtures -- --test-threads=1
git diff tests/contracts   # review every changed action before committing
```

Without `REQUIEM_BLESS`, the same test fails when Core and these files disagree.

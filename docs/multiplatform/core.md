# Requiem Core design

[Plan index](README.md) · Session [#62](https://github.com/davalonie/requiem/issues/62) · Queue [#63](https://github.com/davalonie/requiem/issues/63) · History [#69](https://github.com/davalonie/requiem/issues/69) · Offline [#70](https://github.com/davalonie/requiem/issues/70)

The Rust crate accepts explicit inputs and returns updated logical state plus actions for the
adapter. Supply elapsed time, random seed, connectivity and local inventory as inputs so tests
can replay a session without a device. Leave network, databases and engine bindings to callers.

| Module under `crates/requiem-core/src/` | Responsibility |
| --- | --- |
| `session.rs` | Session transitions, pending commands, engine confirmations and recovery |
| `queue.rs` and `session.rs` | List and play order, hand-picked entries, repeat, shuffle and continuation |
| `algorithms/` | Reusable ranking and deduplication rules as they become shared |
| `cache/` | Variant choice, prefetch candidates and budgets |
| `offline/` | Local availability, fallback and download priorities |
| `history/` and `sync/` | Listening time, eligibility, stable event identity and retry decisions |

## Rules to preserve

- An entry identifies one occurrence of a track. Persist the exact play order, current entry,
  position, repeat mode, manual priorities and schema version. An updated shuffle algorithm
  should not change an order that was already saved.
- Enabling shuffle keeps the current entry and the pending manual run first. “Play next”
  takes priority over that run. Appending to the end is a separate command.
- Reject stale continuation batches after a queue replacement or account change. The server
  selects candidates. The client decides whether to append them.
- Exclude previews and songs shorter than 30 seconds from listens. Count actual listening
  up to the earlier of half the duration or four minutes. Seeking skips audio and adds no
  listening time. Retries reuse the event ID, scoped to the same account and server.
- Give pinned downloads priority over temporary cache. A partial prefetch is insufficient
  for offline playback. Include server, account, track and variant in cache identity.
  Keep a chosen variant stable during playback. Let each storage engine handle eviction.

## First shared test cases

| Input | Expected result |
| --- | --- |
| A playing, X and Y manually queued, two occurrences of B, shuffle enabled | A, X, Y, then each B entry once |
| Insert Z with “Play next” in that state | Z immediately follows A. X and Y keep their order |
| Save during X and restart offline with only the second B complete after X | Restore X if playable, otherwise skip to the available B |
| Seek across half a track and disconnect | No listen until real listening time reaches the threshold |
| Receive a late success after switching accounts | Leave the new account untouched |

## Playback queue in 1.0 (#63)

The native and WASM bindings share [executable examples](../../tests/contracts/README.md).
The 0.X clients still run their existing players until their adapters switch over.

- **Priority.** Each occurrence gets its own ID. `playNext` inserts before the pending
  hand-picked run, `enqueue` after that run, and `append` after the list but before trailing
  suggestions. `undoQueued` targets one upcoming insertion by ID. Changing lists carries
  pending hand-picked entries in play order, including ones dragged farther down.
  An empty queue built by hand waits for Play.
- **Order.** Starting shuffle from the middle starts a new pass from the current occurrence.
  Android's pending manual run wins over the web's old shuffle of all other entries.
  Dragging while shuffled edits play order only. Turning shuffle off recovers list order
  with pending priorities. The adapter supplies a valid starting index for a new list.
  A restart preserves the exact order and position and leaves playback paused. Core rejects
  inconsistent IDs, priorities and counters in its own versioned state. Legacy platform
  formats require conversion by the adapter.
- **Spacing.** Classic uses seeded Fisher–Yates. Smart uses the same permutation to break
  ties, grouping remaining songs by artist, or by album if that provides more useful
  separation. At each step it tries up to eight groups, preferring a change in both credits.
  This heuristic costs O(n log n) time and O(n) space. It can leave adjacent repeats and
  never removes a song to improve spacing. It neither requests candidates nor ranks them.
- **Continuation.** Enabled independently of shuffle, including on an album. With fewer
  than two upcoming entries, request up to ten. Next on the last song waits for one batch.
  An intervening manual insertion satisfies that Next. A pause cancels the pending advance.
  Each batch is checked against account, generation, request and context and deduplicated
  by source and track ID. Retain up to 50 played suggestions by default and the last 200
  removed suggestion identities in that queue. Manual entries have no such limit. Disabling
  continuation drops pending suggestions. Repeat-all wraps without requesting more.
- **Previews.** The adapter clips the temporary load to ten seconds. Changing shuffle during
  the preview edits the main queue. Position and queue identity survive, and only an explicit
  resume request can resume previously playing audio. Previews never enter the saved queue.

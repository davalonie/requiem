# Requiem Core design

[Plan index](README.md) · Session [#62](https://github.com/davalonie/requiem/issues/62) · Queue [#63](https://github.com/davalonie/requiem/issues/63) · History [#69](https://github.com/davalonie/requiem/issues/69) · Offline [#70](https://github.com/davalonie/requiem/issues/70)

The Rust crate accepts explicit inputs and returns updated logical state plus actions for the
adapter. Supply elapsed time, random seed, connectivity and local inventory as inputs so tests
can replay a session without a device. Leave network, databases and engine bindings to callers.

| Module under `crates/requiem-core/src/` | Responsibility |
| --- | --- |
| `playback/` | Session transitions, pending commands, engine confirmations and recovery |
| `queue/` | List and play order, hand-picked entries, repeat, shuffle and continuation |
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

Use the same fixtures in native and WASM tests. Start from the Android cases for
`ShuffleOrdersTest`, `HandPickedQueueTest` and `SavedQueueTest` and the browser tests
for continuation and playback. Treat artist spacing and other smart shuffle changes as
separate product decisions after parity.

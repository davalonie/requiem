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
| `offline.rs` | Which copy plays, what is available offline, what to prepare and which transfers run |
| `listens.rs` | Listening time, eligibility, stable event identity, and the outbox that delivers each listen once |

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

## Listens in 1.0 (#69)

Core measures the song that is playing from the player's own events. The web uses it. Android
keeps `ListeningClock` and `DurableListenQueue` until #67.

- **Time heard.** Between two samples Core adds the smaller of the time elapsed and the advance
  of the position. A pause, a wait for data, a jump and faster playback add nothing extra. An
  advance beyond twice the elapsed time plus half a second is a jump. How often a player
  reports does not change the decision.
- **When it counts.** At half the song or four minutes, whichever comes first. Songs under 30 s
  never count. With an unknown duration, four minutes decide. Core emits `reportListen` once.
- **One occurrence, one listen.** Returning from a preview, reopening the app, retrying a load
  and recovering a lost engine go on with the same listen. The saved session holds the time
  heard and whether it already counted, so a long mix opened again does not count twice. Each
  round of a repeated song, and Play after the last song ended, is another listen.
- **Never a listen.** Previews, preloads and songs skipped before their threshold. A burst of
  skips is one `reportSkips`, a separate signal of preference.
- **Clock.** `atMs` is epoch time that never goes back in a session: a steady clock anchored to
  the time of day. When reporting, the host counts `startedAtMs` back from the present, so a
  clock corrected in the middle of a song does not move the play. Summaries use the
  listener's zone, whenever the play is delivered.
- **Identity.** The id is a UUID (version 8) made from the session seed, the entry and the first
  sound. A restart that lost the report makes the same id and the server keeps one play.
- **Now playing.** `nowPlaying` is emitted at the first real sound of an occurrence, so songs
  skipped while loading are not announced to Navidrome.
- **Delivery.** `listens::Outbox` keeps each listen under the account that heard it, server
  included, until the server confirms it. It sends the kept event as it was, oldest first.
  Only a 422, or a 409 saying that the id belongs to another play, sets a listen aside. Without
  a connection, with an expired session, another account or a server failure, it waits. The host
  saves the outbox after each change. The browser follows the same table with one storage key
  per listen, so that several tabs never overwrite each other's, and sends from memory the ones
  its storage has no room for.
- **Navidrome.** Its play count is told once per listen of a library song and is not retried.
  The private history is the durable record.

Covered by `crates/requiem-core/tests/listens.rs`, the shared example
`listens-through-interruptions`, the table `tests/contracts/listens/delivery.json`, the web
player's tests, and `plays_decided_by_core_arrive_once_whatever_is_lost`, which sends Core's
plays to the real server with lost answers, a restart and a change of account.
`tests/reference/test_conversion.py` compares the totals of 0.X with those of 1.0 after
converting the same data.

## Copies, downloads and playback offline in 1.0 (#70)

`requiem_core::offline` decides and the host carries it out: it downloads, writes, deletes and
measures the network. The web uses the choice of copy and the queue without a connection.
Android keeps its Kotlin rules until #67.

- **Copies.** A library song has three files on the server: light, data-saving and original. An
  outside song has one. `copy_key` names each stored copy by account (server included), source,
  song and variant. A download has its own key, apart from the temporary cache.
- **Available offline.** Only a finished download or a whole copy in the cache. A part never
  counts. An album is available when every song is whole.
- **Choice.** `Chooser` decides when a play starts and keeps it until the play ends. In order:
  the download; without a connection, any whole copy; what the device already holds more of;
  the data-saving copy if the person saves on this network or the connection is too slow; the
  light copy otherwise. On Wi-Fi a stored saving copy does not replace a better one. A change
  of network applies from the next song.
- **A copy the server cannot give.** Before the first byte, ask for the next one: saving, light,
  original. The failed one is not asked for again for ten minutes. Never in the middle of a song.
- **Next song.** `Session::upcoming` gives the real order, with shuffle, hand-picked songs and
  repeat. `NextStart` brings the first 128 KiB of the next library song when the current one has
  20 s in hand. A change of the queue cancels what no longer follows.
- **Transfers.** `turns` says which run now and why the others wait: another account, no
  connection, mobile data, low battery, no space, a song starting, or their turn. Two downloads
  at a time, before what is kept on Wi-Fi, which goes one by one. 256 MiB stay free. Signing
  out stops transfers and deletes nothing.
- **Kept on Wi-Fi.** The weekly list, the favourites and the most played, within 40 % of the
  cache. The cache's own engine removes what was used longest ago. Core never evicts.
- **Settings.** `DataSaver` covers Wi-Fi and mobile data (never, on mobile data, always).
  `Storage` holds the size of the cache, what is kept on Wi-Fi and downloads on mobile data.
  None of them changes the [server's limits](../playback-and-cache.md#server-caches).
- **Queue without a connection.** The host sends `device` with the queued songs that are whole on
  the device. Core goes on with the next one of them, says how many it passed over
  (`skippedOffline`), and asks for no suggestions. If the current song breaks and is whole in
  another copy, it goes on at the same second. With nothing left, it stops there and Play goes
  on when the connection returns. A browser keeps no songs, so its queue waits at its place.
- **A server that fails with everything.** After five songs in a row that cannot start, the queue
  stops there and says so. Next tries one more. The first song that plays starts the count again.
- **Between songs.** The change is the ordinary one: load the next song. Gapless switching is a
  capability of each engine and crossfade is not offered.

Covered by `crates/requiem-core/tests/offline.rs`, against a simulated disk whose cache drops
the oldest copies, the table `tests/contracts/offline/choices.json`, replayed natively and in
WebAssembly, and `frontend/tests/copies.test.js`.

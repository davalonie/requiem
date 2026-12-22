# Playback contract

[Plan index](README.md) · Contract [#61](https://github.com/davalonie/requiem/issues/61) · Svelte [#65](https://github.com/davalonie/requiem/issues/65)

Version 1 is defined in `crates/requiem-contract` and exercised by the shared examples in
[`tests/contracts`](../../tests/contracts/README.md). Each adapter replays the same examples
without a network connection or a real decoder. Field names below are the JSON wire names.

## Boundaries

| Sender → receiver | Messages | Meaning |
| --- | --- | --- |
| Svelte or system controls → session | `play`, `pause`, `stop`, `seek`, `next`, `previous`, `skipTo` | User intent, including remote controls |
| Svelte → session | `replaceQueue`, `playNext`, `enqueue`, `append`, `move`, `remove`, `undoQueued`, `setShuffle`, `setRepeat`, `setContinuation` | Edit the logical queue through the Core |
| Svelte → session | `preview`, `endPreview` | Audition a track, optionally requesting `resumeAfter` |
| Core → player adapter | `preview` | Play a temporary `loadId` for at most `limitMs` and report its end or error |
| Core → player adapter | `load`, `preload`, `cancelPreload`, `play`, `pause`, `stop`, `seek` | Execute an effect supported by the device |
| Core → session | `requestSuggestions`, `reportSkips` | Ask the server for continuation; send one grouped skip signal |
| Session → Core | `device` | The connection came or went, and which queued songs the device keeps whole |
| Core → session | `skippedOffline` | How many songs that are not on the device were passed over |
| Core → session | `nowPlaying`, `reportListen` | Announce the first sound of an entry; keep and deliver a play that counts |
| Server → session | suggestion batch | Candidates for the request it echoes |
| Player → session | `ready`, `playing`, `paused`, `buffering`, `progress`, `ended`, `transitioned`, `interrupted`, `error` | Confirm actual engine activity |
| Session → UI | `snapshot`, `changed`, `capabilities` | Restore an existing session, report revisions and available features |

## Identity and ordering

- Use `version` for contract compatibility, `sessionId` for the playback session and
  `revision` for monotonic state changes. A playback session ID carries no login credentials.
- Assign an `entryId` per queue occurrence. A track reference includes source and track ID.
  Use `commandId` for retries and `loadId` to distinguish successive loads of the same entry.
- Express positions and durations in integer milliseconds. Use `null` for unknown duration.
  A snapshot includes queue entries, play order, current entry, position, playback state,
  repeat mode, shuffle, pending manual entries and capabilities. The optional `preview`
  track is transient. Support the `appended` entry origin separately from `manual` when
  implementing [the queue rules](core.md#playback-queue-in-10-63).
- Serialize changes per session. Acknowledge a command separately from the player's
  confirmation: `applied`, `alreadySatisfied`, `duplicate` or `rejected` with a code. Queue
  edits carry `baseRevision`; a stale one is rejected with `staleRevision`. `next` and
  `previous` may carry `expectedCurrent`: if playback already left that entry, the answer is
  `alreadySatisfied` and nothing advances twice. Request a fresh snapshot after a revision gap.
  Drop callbacks from obsolete loads. Reconnecting the UI never replaces an active queue.
- Report unsupported operations, unavailable tracks, expired sessions, interrupted playback
  and storage errors with stable codes. Include the affected entry and whether retry is useful.
  Svelte localizes the explanation. Keep user credentials out of error text.

## Example for the test adapter

With entry `a` playing and `b` next, a headset requests one step. The session asks the Core
for the target, then issues a load. The engine's old `ended` for `a` arrives after `b` starts.
Abridged from [`headset-next-late-ended.json`](../../tests/contracts/playback/headset-next-late-ended.json):

```json
[
  {"input":"command","envelope":{"version":1,"sessionId":"s1","commandId":"c2","origin":"mediaButton","atMs":6000,"type":"next"}},
  {"type":"load","entryId":"e2","loadId":"l2","positionMs":0,"play":true},
  {"input":"player","envelope":{"version":1,"sessionId":"s1","atMs":6000,"type":"ended","loadId":"l1"}},
  {"actions":[]}
]
```

Expected result: the stale `ended` has no effect, `b` plays once and a returning UI sees `b`.
If the engine already transitioned to `b` automatically, reconcile its confirmation without
issuing another advance. Repeat with a duplicate request, a load failure and an account change.

## Optional capabilities

Expose offline downloads, cache settings, system volume, media controls, tray and file import
individually. Screen size determines layout. Capability flags determine which actions can run.
Use the same fixtures for the simulated player, native plugins and browser adapter.

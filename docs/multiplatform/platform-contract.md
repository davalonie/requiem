# Playback contract proposal

[Plan index](README.md) · Contract [#61](https://github.com/davalonie/requiem/issues/61) · Svelte [#65](https://github.com/davalonie/requiem/issues/65)

This is a starting point for the shared fixtures. Agree on the wire format and error cases in
[#61](https://github.com/davalonie/requiem/issues/61) before implementing the final plugins. Each adapter should support the same example
without a network connection or a real decoder.

## Boundaries

| Sender → receiver | Messages | Meaning |
| --- | --- | --- |
| Svelte or system controls → session | `play`, `pause`, `stop`, `seek`, `next`, `previous` | User intent, including remote controls |
| Svelte → session | `replaceQueue`, `playNext`, `append`, `move`, `remove`, `shuffle`, `repeat` | Edit the logical queue through the Core |
| Core → player adapter | `load`, `preload`, `play`, `pause`, `stop`, `seek`, `setVolume` | Execute an effect supported by the device |
| Player → session | `ready`, `playing`, `paused`, `buffering`, `progress`, `ended`, `transitioned`, `interrupted`, `error` | Confirm actual engine activity |
| Session → UI | `snapshot`, `changed`, `capabilities` | Restore an existing session, report revisions and available features |

## Identity and ordering

- Use `version` for contract compatibility, `sessionId` for the playback session and
  `revision` for monotonic state changes. A playback session ID carries no login credentials.
- Assign an `entryId` per queue occurrence. A track reference includes source and track ID.
  Use `commandId` for retries and `loadId` to distinguish successive loads of the same entry.
- Express positions and durations in integer milliseconds. Use `null` for unknown duration.
  A snapshot includes queue entries, play order, current entry, position, playback state,
  repeat mode, shuffle, pending manual entries and capabilities.
- Serialize changes per session. Acknowledge a command separately from the player's
  confirmation. Reject stale queue edits and request a fresh snapshot after a revision gap.
  Drop callbacks from obsolete loads. Reconnecting the UI never replaces an active queue.
- Report unsupported operations, unavailable tracks, expired sessions, interrupted playback
  and storage errors with stable codes. Include the affected entry and whether retry is useful.
  Svelte localizes the explanation. Keep user credentials out of error text.

## Example for the test adapter

With entry `a` playing and `b` next, a headset requests one step. The session asks the Core
for the target, then issues a load. An old callback for `a` arrives while `b` is loading.

```json
[
  {"version":1,"sessionId":"s1","commandId":"c7","type":"next","revision":12},
  {"sessionId":"s1","commandId":"c7","type":"load","entryId":"b","loadId":"l2","positionMs":0},
  {"sessionId":"s1","type":"ended","entryId":"a","loadId":"l1"},
  {"sessionId":"s1","type":"playing","entryId":"b","loadId":"l2"}
]
```

Expected result: the stale `ended` has no effect, `b` plays once and a returning UI sees `b`.
If the engine already transitioned to `b` automatically, reconcile its confirmation without
issuing another advance. Repeat with a duplicate request, a load failure and an account change.

## Optional capabilities

Expose offline downloads, cache settings, system volume, media controls, tray and file import
individually. Screen size determines layout. Capability flags determine which actions can run.
Use the same fixtures for the simulated player, native plugins and browser adapter.

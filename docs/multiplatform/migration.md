# Migration and release checks

[Plan index](README.md) · [#72](https://github.com/davalonie/requiem/issues/72)

The current web and Android clients remain usable during the transition. The iOS prototype
provides a reference for navigation and sign-in. Keep each change small enough to test and
revert independently.

## Order of work

1. **Capture existing behavior.** Use the lab, the current Android tests and browser tests.
   Record intentional differences in [#61](https://github.com/davalonie/requiem/issues/61). Start independent desktop and iPhone experiments.
2. **Prepare the workspace and bridge.** Move one set of paths at a time with its build
   consumers. Load the packaged UI through Tauri and replay a simulated player session.
3. **Prove the shared rules.** Test the Rust Core with fixed inputs. Compare native and
   WASM results before retiring the old decision logic. Only one player should emit listens.
4. **Connect real audio.** Validate playback first, then restoration, history and offline
   policies. Retire a legacy path only after the replacement passes the relevant checks.
5. **Rehearse release and recovery.** Use a copy of test data. Exercise the previous reader
   against persisted data or provide a tested recovery path before changing the format.
   Reverting a commit alone cannot restore data lost in a migration.

## Evidence for each client

| Scenario | Expected observation |
| --- | --- |
| Two duplicates, manual insertion and shuffle | Same entry IDs in the same order with the same seed |
| Automatic transition followed by a remote command | One advance for each distinct action |
| Disconnect during a partial download | Only complete tracks are offered for offline use |
| Switch accounts with a request in flight | No cross-account audio, history or queue update |
| Reconnect after sending a listen without receiving its acknowledgement | One history entry |
| Restart or update an existing installation | Recover valid state, retain downloads and handle incompatible data explicitly |

In [#72](https://github.com/davalonie/requiem/issues/72) record platform, version, device or browser, revision, scenario, result and evidence.
Mark unsupported features separately from untested ones. Document known differences in
user guides and identify a recovery option before deciding whether to publish.

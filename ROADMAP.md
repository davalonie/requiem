# Requiem 1.0 roadmap

The goal is to make the same playback decisions on Android, iOS, desktop and the web.
The first test is simple. Queue two tracks by hand, enable shuffle, press Next from a headset
and reopen the player. Every client should play the first hand-picked track exactly once.

This is a plan. The [installation guide](docs/installation.md) covers the released software.
Since 19-12-2026, [#59](https://github.com/davalonie/requiem/issues/59) also replaces FastAPI with a Rust server; FastAPI 0.X
stays as the behaviour reference ([architecture](docs/multiplatform/architecture.md)).
Follow [#59](https://github.com/davalonie/requiem/issues/59) for live progress, assignments and dependencies. There is no scheduled release date.

## Where to start

| Work that can start independently | Next handoff |
| --- | --- |
| **davalonie** — Prepare the workspace [#60](https://github.com/davalonie/requiem/issues/60) and the contract [#61](https://github.com/davalonie/requiem/issues/61) | Share example commands, events and a simulated player with all three platform developers |
| **serbarrherr** — Test [desktop](docs/multiplatform/desktop.md) playback [#66](https://github.com/davalonie/requiem/issues/66) | Report libmpv streaming, seeking and packaging results, starting on Linux |
| **aleamoalo** — Test [iOS](docs/multiplatform/ios.md) delivery [#55](https://github.com/davalonie/requiem/issues/55) | Establish whether a device build can be installed and play authenticated audio with the screen locked |

Desktop and iOS can use a test queue once [#61](https://github.com/davalonie/requiem/issues/61) and [#64](https://github.com/davalonie/requiem/issues/64) land. Switch to real queue decisions
after [#63](https://github.com/davalonie/requiem/issues/63). Add history and offline features when their own contracts pass. A missing optional
feature on one platform should be visible in its capability report.

## Milestones

| Milestone | Work | Evidence to move forward |
| --- | --- | --- |
| [Foundation](https://github.com/davalonie/requiem/milestone/1) | Layout [#60](https://github.com/davalonie/requiem/issues/60), contract [#61](https://github.com/davalonie/requiem/issues/61), Tauri [#64](https://github.com/davalonie/requiem/issues/64), Svelte [#65](https://github.com/davalonie/requiem/issues/65) | The same bundled UI reads simulated playback state on desktop and mobile |
| [Shared Core](https://github.com/davalonie/requiem/milestone/2) | Rust session [#62](https://github.com/davalonie/requiem/issues/62), queue [#63](https://github.com/davalonie/requiem/issues/63), listens [#69](https://github.com/davalonie/requiem/issues/69), offline policy [#70](https://github.com/davalonie/requiem/issues/70) | Reproducible queue, restore and recovery scenarios pass |
| [Platform Integration](https://github.com/davalonie/requiem/milestone/3) | Desktop [#66](https://github.com/davalonie/requiem/issues/66), iOS [#55](https://github.com/davalonie/requiem/issues/55), Android [#67](https://github.com/davalonie/requiem/issues/67), browser [#68](https://github.com/davalonie/requiem/issues/68), builds [#71](https://github.com/davalonie/requiem/issues/71) | Each adapter plays real audio and reports results on its supported systems |
| [Release](https://github.com/davalonie/requiem/milestone/4) | Readiness review [#72](https://github.com/davalonie/requiem/issues/72) | Upgrade, recovery and distribution evidence is available for each target |

See the [technical plan](docs/multiplatform/README.md), [migration checks](docs/multiplatform/migration.md)
and [contribution guide](CONTRIBUTING.md).

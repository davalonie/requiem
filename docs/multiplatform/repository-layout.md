# Repository layout for 1.0

[Plan index](README.md) · [#60](https://github.com/davalonie/requiem/issues/60)

These are destination paths. Consult [the current layout](../development.md) before opening
a PR. The initial documentation change moves no source files.

```text
requiem/
├── Cargo.toml, Cargo.lock          Rust workspace and shared dependency versions
├── server/                         Python API, integrations, tests and Dockerfile
├── frontend/
│   ├── src/                        Shared Svelte screens, stores and translations
│   │   └── platform/
│   │       ├── contracts/          UI-facing commands, snapshots and capabilities
│   │       ├── tauri/              Native bridge client
│   │       └── web/                Browser media and storage APIs
│   └── tests/
├── crates/
│   ├── requiem-core/src/           Pure decisions and portable state
│   ├── requiem-native/             Shared native coordination where needed
│   ├── requiem-storage/            Reusable native persistence and migrations
│   ├── requiem-ffi/                Native bindings when a service calls Rust directly
│   └── requiem-wasm/               wasm-bindgen exports
├── plugins/
│   ├── tauri-plugin-playback/
│   │   ├── src/desktop/            Rust and libmpv
│   │   ├── android/                Kotlin and Media3
│   │   └── ios/                    Swift and AVPlayer
│   ├── tauri-plugin-downloads/     Platform transfers and storage access
│   └── tauri-plugin-device/        Platform capabilities and OS integrations
├── src-tauri/
│   ├── src/                        Startup, plugin registration and wiring
│   ├── capabilities/               Permissions for each window and target
│   ├── icons/
│   ├── gen/{android,apple}/        Tauri-generated platform projects
│   ├── tauri.conf.json
│   └── Cargo.toml
├── tests/{contracts,fixtures,scenarios}/
├── .github/workflows/
└── config/, docs/, tools/, compose.yaml
```

## Moving existing code

| Current source | Destination and constraints |
| --- | --- |
| `middleware/frontend/` | `frontend/`. Move with Docker build context, Vite, Android asset bundling, tooling and CI filters |
| Remaining `middleware/` | `server/`. Update Compose, image builds, tests and lab scripts together |
| `android/` | Extract reusable Kotlin into plugins. Keep the existing app buildable through the upgrade rehearsal |
| `ios/` | Preserve the Swift prototype until the Tauri app passes the physical device checks |
| Browser player store | Move browser effects into `platform/web/` and shared decisions into `requiem-core` |

Add crates as real consumers appear. Keep hand-written player services and rules outside
generated projects. Document any native project settings that must survive regeneration
and test a clean regeneration before relying on them. Keep signing keys and SDKs outside
the tracked tree. See [migration](migration.md).

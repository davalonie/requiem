# Repository layout for 1.0

[Plan index](README.md) · [#60](https://github.com/davalonie/requiem/issues/60)

These are destination paths. Consult [the current layout](../development.md) before opening
a PR. Already in place on the `requiem-1.0` branch: `frontend/`, the Cargo workspace,
`crates/requiem-{contract,core,wasm,ffi}`, `server/`, `src-tauri/`, `plugins/` and `tests/{contracts,reference}`.

```text
requiem/
├── Cargo.toml, Cargo.lock          Rust workspace and shared dependency versions
├── server/                         Rust server: accounts, library, audio, providers and jobs
├── middleware/                     FastAPI 0.X, kept as the reference until each route is replaced
├── helper/                         Python helper for yt-dlp and ytmusicapi (name settled in #81)
├── frontend/
│   ├── src/                        Shared Svelte screens, stores and translations
│   │   └── platform/
│   │       ├── contracts/          UI-facing commands, snapshots and capabilities
│   │       ├── desktop/, android/, ios/   What each installed app asks its native side
│   │       └── web/                Browser media and storage APIs
│   └── tests/
├── crates/
│   ├── requiem-contract/src/       Versioned wire types shared by every binding (#61)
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
│   └── tauri-plugin-device/        The orders of the Android app, answered by Kotlin in android/
├── src-tauri/
│   ├── src/                        Startup, `home/` (account, kept answers, downloads), `desktop/` and `phone/` (iPhone)
│   ├── capabilities/               Permissions for each window and target
│   ├── icons/
│   ├── gen/apple/                  Tauri-generated project. Android's is android/
│   ├── tauri.conf.json
│   └── Cargo.toml
├── tests/
│   ├── contracts/                  Shared playback examples replayed by every binding
│   └── reference/                  Frozen 0.X captures and the differential comparator (#74)
├── .github/workflows/
└── config/, docs/, tools/, compose.yaml
```

## Moving existing code

| Current source | Destination and constraints |
| --- | --- |
| `middleware/frontend/` | Done: `frontend/`, with the image built from the repository root |
| Remaining `middleware/` | Not moved. Each route is rewritten in `server/` (Rust) once its reference scenario passes, then retired; the Python that survives goes to the helper |
| `android/` | Done: it stays the app's Android project, with Tauri's library inside. Signing, services and data did not move |
| `ios/` | Preserve the Swift prototype until the Tauri app passes the physical device checks |
| Browser player store | Move browser effects into `platform/web/` and shared decisions into `requiem-core` |

Add crates as real consumers appear. Keep hand-written player services and rules outside
generated projects. Document any native project settings that must survive regeneration
and test a clean regeneration before relying on them. Keep signing keys and SDKs outside
the tracked tree. See [migration](migration.md).

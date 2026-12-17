# Browser plan

[Plan index](README.md) · [#68](https://github.com/davalonie/requiem/issues/68) · Lead: davalonie

Use the Svelte interface with `crates/requiem-wasm/` and wasm-bindgen. JavaScript controls
HTMLAudioElement, Media Session, request credentials and browser storage. The browser
build must work without the Tauri runtime.

## Transition

1. Capture current behavior in `middleware/frontend/src/lib/stores/playerStore.js`.
   Check the differences from Android for shuffle and hand-picked tracks.
2. With [#63](https://github.com/davalonie/requiem/issues/63) and [#65](https://github.com/davalonie/requiem/issues/65), route commands through the [contract](platform-contract.md).
   Translate audio events and system controls once. Remove duplicate queue decisions after
   the fixture results agree.
3. Build the WASM module with the frontend in development, CI and the server image.
   Test a cold load, a cached page after an upgrade and an unavailable module.
4. With [#69](https://github.com/davalonie/requiem/issues/69) and [#70](https://github.com/davalonie/requiem/issues/70), scope pending listens and offline inventory by account. Consider
   IndexedDB for metadata and Cache API for audio. Check that bytes still exist after
   quota pressure before offering offline playback.

## Acceptance

Replay the [Core scenarios](core.md) using the same fixture and seed as native tests.
Check automatic advance, refresh, session expiry and an interrupted connection.
Report actual storage and background limitations per browser. Keep Web Workers optional
until measurements justify them.

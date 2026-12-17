# Target architecture for Requiem 1.0

[Plan index](README.md) · [#59](https://github.com/davalonie/requiem/issues/59) · Tauri foundation [#64](https://github.com/davalonie/requiem/issues/64)

Keep FastAPI as the public server and Svelte as the interface. Use Tauri 2 for the three
native clients. Compile the same Rust decision logic natively and to WebAssembly.
Each device owns its playback session. Synchronizing listening history does not transfer
a live queue between devices.

```mermaid
flowchart TD
    UI["Shared Svelte interface"] <--> API["Library and account API"]
    UI <--> T["Tauri 2 commands and events"]
    UI <--> JS["Browser adapter"]
    T <--> A["Android service · Kotlin + Media3"]
    T <--> I["iOS session · Swift + AVPlayer"]
    T <--> D["Desktop session · Rust + libmpv"]
    A <--> N["Requiem Core · native Rust per session"]
    I <--> N
    D <--> N
    JS <--> W["Requiem Core · WASM"]
    JS <--> H["HTMLAudioElement + Media Session"]
    API <--> S["Python server"]
    A & I & D & H <-->|Audio| S
```

The API connection above is logical. Browser requests use the web session. Installed clients
use a platform transport for the configured server. Keep account credentials out of queue
entries, persisted playback snapshots and logs. Bundle the UI with native apps so that an
unreachable server does not prevent opening the local library.

## Ownership

| Layer | Owns | Example |
| --- | --- | --- |
| Python server | Access, library, recommendations, stream variants and durable account history | Return related tracks for the end of a queue |
| Svelte | Navigation, presentation and user intent | Display the play order and request a move |
| Rust Core | Queue rules, progression, eligibility, history decisions and versioned logical state | Discard a suggestion returned for a previous queue |
| Platform session | Lifetime, serial delivery of input, reconciliation with the player and storage | Handle a headset command with the UI closed |
| Audio engine | Decoding, buffering, playback position and actual transitions | Report when the next track starts |

## One session per player

The native session can outlive a window. On Android it must also start from a car or headset
without launching a Tauri activity. The session owns one Core instance. When the UI returns,
it subscribes and reads a snapshot. A native plugin forwards commands to the existing session.

Audio flows between the authenticated source, local storage and the engine. Only commands,
metadata and events cross the UI bridge. Native players may preload or automatically advance
through an order supplied by the Core. A confirmed transition reconciles that order once.

See [platform contract](platform-contract.md) and [repository layout](repository-layout.md).

//! Wire contract between the interface, the playback session, Requiem Core and each player (#61).
//!
//! Every type serialises to camelCase JSON with a `type` tag, so Svelte, Kotlin, Swift and the
//! desktop plugin exchange the same documents as `tests/contracts/playback/*.json`. Positions and
//! durations are integer milliseconds. Identifiers are opaque strings and never carry credentials.
//!
//! Compatibility: a reader rejects a message whose `version` is higher than [`CONTRACT_VERSION`].
//! Adding an optional field keeps the version; removing or renaming one raises it.

pub mod device;
pub mod listening;
pub mod playback;
pub mod suggestions;

pub use device::*;
pub use listening::*;
pub use playback::*;
pub use suggestions::*;

/// Version of this contract. Raise it on any breaking change to a message.
pub const CONTRACT_VERSION: u32 = 1;

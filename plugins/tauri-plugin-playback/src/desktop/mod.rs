//! The player of computers, over libmpv (#66). The session does not use it yet: it still has the simulated one.

#[cfg(target_os = "macos")]
mod authorities;
mod ffi;
mod mpv;

#[cfg(target_os = "macos")]
pub use authorities::write as write_authorities;
pub use mpv::{Engine, EngineError, EntryId, Event, Failure, Finish, Media, Output};

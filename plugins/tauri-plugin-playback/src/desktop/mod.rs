//! The player of computers, over libmpv (#66). The session does not use it yet: it still has the simulated one.

mod ffi;
mod mpv;

pub use mpv::{Engine, EngineError, EntryId, Event, Failure, Finish, Media, Output};

//! Requiem Core: the playback rules every client shares (#62, #63, #69, #70).
//!
//! [`Session::handle`] takes one [`Input`](requiem_contract::Input) (a command, a player confirmation, a
//! suggestion batch, a tick or an account change, each with its time) and returns the actions the host must
//! carry out plus an acknowledgement. Core performs no I/O and reads no clock or entropy, so the same inputs
//! give the same state and actions natively, in WASM and in tests.

pub mod listens;
pub mod offline;
mod queue;
pub mod rng;
mod session;
pub mod sim;

pub use session::{Config, Output, Rules, SAVED_SCHEMA, Saved, Session};

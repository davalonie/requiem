//! Requiem's recommendation rules (#87): which recordings fit a radio, a list or the end of a
//! queue, in which order, and why.
//!
//! The engine is deterministic and explainable. The server gathers the account's history
//! ([`Taste`]), the candidates (the library, the history and the providers of #86) and the
//! request; [`select`] answers the picks with the rules that placed each one and a count of
//! what was left out and why. The same inputs and seed give the same answer. There is no
//! model, training or outside call here: locating and playing audio come afterwards.

pub mod matching;
mod model;
pub mod recording;
mod select;
pub mod taste;
pub mod text;

pub use model::*;
pub use select::{
    BURST_MS, MAX_SIZE, RECENT_MS, REDISCOVERY_DAYS, SHARED_SESSIONS, SKIP_PENALTY,
    STRONG_SHARED_SESSIONS, STRONG_SHARED_SHARE, STRONG_SIMILARITY, WEIGHTS, Weights, counted,
    known_share, select,
};
pub use taste::{Listen, Mark, Reported, Taste};

#[cfg(test)]
mod tests;

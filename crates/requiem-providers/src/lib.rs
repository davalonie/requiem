//! External music metadata for Requiem 1.0 (#86), feeding the recommendation engine of #54.
//!
//! Each capability (identity, similarity, recordings, covers, photos, calendar) has its own ordered list
//! of providers. Only public catalogue names and identifiers leave the server ([`Query`]); every
//! failure has a stable meaning ([`Outcome`]); quotas are shared by all accounts; answers are cached;
//! the installation and each person can switch outgoing requests off. With no provider available the
//! caller keeps working from the local library.
//!
//! No I/O happens here: the server supplies an async transport and the study tool a blocking one.

pub mod adapters;
pub mod broker;
pub mod contract;
pub mod http;

pub use broker::{
    Attempt, Broker, Freshness, ProviderPolicy, Resolution, Resolved, Settings, Unavailable,
    UserChoice,
};
pub use contract::*;
pub use http::{HttpRequest, HttpResponse, Transport, TransportError};

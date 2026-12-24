//! Settings from the environment. An empty variable is one that is not set: Compose passes
//! `MUSIC_PUBLIC_ORIGIN: ${MUSIC_PUBLIC_ORIGIN:-}` as an empty text.
use std::ffi::OsString;
use std::io;
use std::net::SocketAddr;

pub(crate) fn text(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

pub(crate) fn path(key: &str) -> Option<OsString> {
    std::env::var_os(key).filter(|v| !v.is_empty())
}

pub(crate) fn number<T: std::str::FromStr>(key: &str) -> io::Result<Option<T>> {
    let parse = |v: String| v.trim().parse().map_err(|_| invalid(key));
    text(key).map(parse).transpose()
}

pub(crate) fn invalid(key: &str) -> io::Error {
    io::Error::other(format!("invalid {key}"))
}

/// Where the server listens: `REQUIEM_LISTEN`, or only this machine.
pub fn listen() -> io::Result<SocketAddr> {
    let value = text("REQUIEM_LISTEN").unwrap_or_else(|| "127.0.0.1:8080".to_owned());
    value.parse().map_err(|_| invalid("REQUIEM_LISTEN"))
}

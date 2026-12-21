//! The request a provider wants sent and the response it gets back. The crate does no I/O: the server
//! (Tokio) and the measurement tool each supply a [`Transport`].

use serde::{Deserialize, Serialize};

use crate::contract::ProviderId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpRequest {
    pub provider: ProviderId,
    /// Always `https://<provider host>/…`, GET.
    pub url: String,
    /// Only `User-Agent` and `Accept`: no cookies, no authorization, no client address.
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransportError {
    /// The deadline passed before a complete response.
    TimedOut,
    /// DNS, TLS or connection failure, or a redirect off the provider's host.
    Unreachable,
    /// The caller gave up (the person left the screen, the job was cancelled).
    Cancelled,
}

pub trait Transport {
    /// Send a GET and return within `timeout_ms`. Follow a redirect only to a host the provider
    /// [allows](crate::ProviderId::allows); otherwise answer `Unreachable`.
    fn send(
        &mut self,
        request: &HttpRequest,
        timeout_ms: u64,
    ) -> Result<HttpResponse, TransportError>;
}

/// Percent-encode a query value (RFC 3986 unreserved characters stay as they are).
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodes_reserved_and_non_ascii_bytes() {
        assert_eq!(
            super::encode("artist:\"Natos y Waor\""),
            "artist%3A%22Natos%20y%20Waor%22"
        );
        assert_eq!(super::encode("Rosalía"), "Rosal%C3%ADa");
    }
}

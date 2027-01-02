//! Whom this Mac trusts, in a file for libmpv. Its TLS there is Mbed TLS, which neither knows the system's keychain nor
//! checks anything until it is given a list.

use std::io::{self, Write};
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};

/// Leaves in `file` the certificates that the rest of the app trusts, those the person added among them.
pub fn write(file: &Path) -> io::Result<()> {
    let found = rustls_native_certs::load_native_certs();
    if found.certs.is_empty() {
        return Err(io::Error::other(format!(
            "no authorities: {:?}",
            found.errors
        )));
    }
    let new = file.with_extension("new");
    let mut out = io::BufWriter::new(std::fs::File::create(&new)?);
    for certificate in &found.certs {
        out.write_all(b"-----BEGIN CERTIFICATE-----\n")?;
        for line in STANDARD.encode(certificate).as_bytes().chunks(64) {
            out.write_all(line)?;
            out.write_all(b"\n")?;
        }
        out.write_all(b"-----END CERTIFICATE-----\n")?;
    }
    out.into_inner()?.sync_all()?;
    std::fs::rename(new, file)
}

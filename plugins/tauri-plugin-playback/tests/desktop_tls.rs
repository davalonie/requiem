//! The session travels in the request, so libmpv must know whom it is talking to. A server of these tests over HTTPS,
//! with an authority made for the occasion.
#![cfg(desktop)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use tauri_plugin_playback::desktop::{Engine, Event, Failure, Finish, Media, Output};

/// A tenth of a second of silence: 8 kHz, 16 bits, one channel.
fn song() -> Vec<u8> {
    let mut wav = b"RIFF\x64\x06\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x40\x06\0\0".to_vec();
    wav.resize(44 + 1_600, 0);
    wav
}

struct Server {
    url: String,
    /// The certificate of its authority.
    #[cfg_attr(windows, allow(dead_code))]
    authority: String,
    /// How many requests it read.
    asked: Arc<AtomicUsize>,
}

// rustls no longer likes ring, which has no post-quantum algorithms. This talks to itself.
#[allow(deprecated)]
fn serve() -> Server {
    let (ca_key, key) = (KeyPair::generate().unwrap(), KeyPair::generate().unwrap());
    let mut ca = CertificateParams::new(Vec::new()).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let authority = ca.self_signed(&ca_key).unwrap().pem();
    let leaf = CertificateParams::new(vec!["localhost".into()]).unwrap();
    let leaf = leaf.signed_by(&key, &Issuer::new(ca, ca_key)).unwrap();
    let key = PrivateKeyDer::try_from(key.serialize_der()).unwrap();
    let config =
        ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![leaf.der().clone()], key)
            .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "https://localhost:{}/song",
        listener.local_addr().unwrap().port()
    );
    let asked = Arc::new(AtomicUsize::new(0));
    let (config, count) = (Arc::new(config), asked.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tls = StreamOwned::new(ServerConnection::new(config.clone()).unwrap(), stream);
            let mut tls = BufReader::new(tls);
            let mut line = String::new();
            // Ends with an error when whoever calls does not trust it.
            while tls.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            if line.trim().is_empty() && !line.is_empty() {
                count.fetch_add(1, Ordering::Relaxed);
                let body = song();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = tls.get_mut().write_all(&[head.into_bytes(), body].concat());
                tls.get_mut().conn.send_close_notify();
                let _ = tls.get_mut().flush();
            }
        }
    });
    Server {
        url,
        authority,
        asked,
    }
}

fn play(engine: &Engine, url: &str) -> Finish {
    let media = Media {
        url: url.into(),
        ..Media::default()
    };
    let entry = engine.load(&media, true).unwrap();
    let end = Instant::now() + Duration::from_secs(40);
    while Instant::now() < end {
        if let Some(Event::Finished { entry: of, how }) = engine.wait(Duration::from_millis(200))
            && of == entry
        {
            return how;
        }
    }
    panic!("it never ended");
}

#[test]
fn a_server_nobody_vouches_for_hears_nothing() {
    let server = serve();
    let engine = Engine::new(Output::Silent).unwrap();
    assert_eq!(play(&engine, &server.url), Finish::Failed(Failure::Source));
    assert_eq!(server.asked.load(Ordering::Relaxed), 0);
}

/// Windows is not given lists: it has its own.
#[cfg(unix)]
mod lists {
    use super::*;
    use std::path::PathBuf;

    struct File(PathBuf);

    impl File {
        fn new(name: &str, text: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("requiem-{}-{name}.pem", std::process::id()));
            std::fs::write(&path, text).unwrap();
            Self(path)
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn a_server_with_its_authority_plays() {
        let server = serve();
        let list = File::new("its-authority", &server.authority);
        let engine = Engine::trusting(Output::Silent, &list.0).unwrap();
        assert_eq!(play(&engine, &server.url), Finish::End);
        assert!(server.asked.load(Ordering::Relaxed) > 0);

        let other = File::new("another-authority", &serve().authority);
        let engine = Engine::trusting(Output::Silent, &other.0).unwrap();
        assert_eq!(play(&engine, &server.url), Finish::Failed(Failure::Source));
    }

    /// One certificate that Mbed TLS cannot read would leave the app without any server.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_list_of_the_system_is_read_whole() {
        let server = serve();
        let list = File::new("system", "");
        tauri_plugin_playback::desktop::write_authorities(&list.0).unwrap();
        let engine = Engine::trusting(Output::Silent, &list.0).unwrap();
        assert_eq!(play(&engine, &server.url), Finish::Failed(Failure::Source));

        let whole = std::fs::read_to_string(&list.0).unwrap() + &server.authority;
        std::fs::write(&list.0, whole).unwrap();
        let engine = Engine::trusting(Output::Silent, &list.0).unwrap();
        assert_eq!(play(&engine, &server.url), Finish::End);
    }
}

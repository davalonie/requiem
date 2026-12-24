//! The two small commands a container needs, without opening the server (#91).
//!
//! - `requiem-server setup [ROOT] [--external]`: the first start of an installation. It creates the
//!   persistent folders with the configured owner, and the technical key of the bundled Navidrome. It
//!   never replaces a key nor changes a folder that holds data, so it runs on every start.
//! - `requiem-server health`: whether this container's server answers. It wakes nothing up: `/health`
//!   does not touch the Python helper.
use crate::env;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const PASSWORD: &str = "keys/navidrome-admin.password";
/// Marks an installation whose accounts Requiem manages (#77).
const MANAGED: &str = "keys/managed";
/// `(folder, only for the bundled Navidrome, mode)`. `music/.store` keeps each song once; the
/// libraries link to it (#18).
const FOLDERS: [(&str, bool, u32); 7] = [
    ("data", false, 0o700),
    ("cache", false, 0o700),
    ("music", true, 0o755),
    ("music/shared", true, 0o755),
    ("music/.store", true, 0o700),
    ("navidrome", true, 0o755),
    ("keys", true, 0o700),
];

struct Owner {
    uid: u32,
    gid: u32,
}

impl Owner {
    fn own(&self, path: &Path) -> io::Result<()> {
        let (uid, gid) = (
            rustix::fs::Uid::from_raw(self.uid),
            rustix::fs::Gid::from_raw(self.gid),
        );
        Ok(rustix::fs::chown(path, Some(uid), Some(gid))?)
    }
}

fn create(path: &Path, content: &[u8]) -> io::Result<bool> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
    match file {
        Ok(mut file) => {
            file.write_all(content)?;
            file.sync_all()?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Creates what is missing under `root` and returns it, with the folders of somebody else.
fn prepare(root: &Path, owner: &Owner, external: bool) -> io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut created, mut foreign) = (Vec::new(), Vec::new());
    // Navidrome's folder is new only in a new installation. Only then does Requiem manage the
    // accounts: one that already had people keeps its own way of signing in.
    let fresh = !external && !root.join("navidrome").try_exists()?;
    for (name, bundled, mode) in FOLDERS {
        if bundled && external {
            continue;
        }
        let folder = root.join(name);
        if !folder.try_exists()? {
            DirBuilder::new()
                .recursive(true)
                .mode(mode)
                .create(&folder)?;
            owner.own(&folder)?;
            created.push(folder);
        } else if fs::metadata(&folder)?.uid() == 0 && fs::read_dir(&folder)?.next().is_none() {
            // Docker creates a missing bind-mount source as an empty folder of root.
            owner.own(&folder)?;
        } else if name != "music" && ![0, owner.uid].contains(&fs::metadata(&folder)?.uid()) {
            foreign.push(folder);
        }
    }
    if external {
        return Ok((created, foreign));
    }
    let mut random = [0u8; 40];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let password = URL_SAFE_NO_PAD.encode(random) + "\n";
    for (name, content, wanted) in [(PASSWORD, password.as_bytes(), true), (MANAGED, b"", fresh)] {
        let path = root.join(name);
        if wanted && create(&path, content)? {
            owner.own(&path)?;
            created.push(path);
        }
    }
    Ok((created, foreign))
}

fn setup(args: &[String]) -> io::Result<bool> {
    let external = args.iter().any(|a| a == "--external");
    let root = args.iter().find(|a| !a.starts_with("--"));
    let root = PathBuf::from(root.map_or("/srv", String::as_str));
    let owner = Owner {
        uid: env::number("MUSIC_UID")?.unwrap_or(1000),
        gid: env::number("MUSIC_GID")?.unwrap_or(1000),
    };
    let (created, foreign) = prepare(&root, &owner, external)?;
    let short = |path: &Path| {
        path.strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    for path in &created {
        println!("created {}", short(path));
    }
    for path in &foreign {
        eprintln!(
            "{} belongs to somebody else: the services run as {}:{}",
            short(path),
            owner.uid,
            owner.gid
        );
    }
    if created.is_empty() {
        println!("folders and keys were ready; nothing was changed");
    }
    Ok(foreign.is_empty())
}

fn healthy(mut addr: SocketAddr) -> io::Result<bool> {
    if addr.ip().is_unspecified() {
        addr.set_ip(match addr {
            SocketAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        });
    }
    let limit = Duration::from_secs(3);
    let mut server = TcpStream::connect_timeout(&addr, limit)?;
    server.set_read_timeout(Some(limit))?;
    server.set_write_timeout(Some(limit))?;
    server.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
    let mut answer = Vec::new();
    server.take(4096).read_to_end(&mut answer)?;
    Ok(answer.starts_with(b"HTTP/1.1 200 "))
}

/// The exit code, when `args` name one of these commands.
pub fn command(args: &[String]) -> Option<i32> {
    let (name, rest) = args.split_first()?;
    let done = match name.as_str() {
        "setup" => setup(rest),
        "health" => env::listen().and_then(healthy),
        _ => return None,
    };
    Some(match done {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("{name}: {e}");
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn me(dir: &Path) -> Owner {
        let meta = fs::metadata(dir).unwrap();
        Owner {
            uid: meta.uid(),
            gid: meta.gid(),
        }
    }

    #[test]
    fn the_first_start_prepares_and_the_next_ones_change_nothing() {
        let dir = tempdir().unwrap();
        let owner = me(dir.path());
        let (created, foreign) = prepare(dir.path(), &owner, false).unwrap();
        assert_eq!((created.len(), foreign.len()), (9, 0));
        let password = fs::read_to_string(dir.path().join(PASSWORD)).unwrap();
        assert!(password.trim().len() >= 50);
        assert!(dir.path().join(MANAGED).exists());
        for (name, _, mode) in FOLDERS {
            let found = fs::metadata(dir.path().join(name)).unwrap().mode() & 0o777;
            assert_eq!(found, mode, "{name}");
        }
        let mode = fs::metadata(dir.path().join(PASSWORD)).unwrap().mode();
        assert_eq!(mode & 0o777, 0o600);

        let (created, _) = prepare(dir.path(), &owner, false).unwrap();
        assert!(created.is_empty());
        assert_eq!(
            fs::read_to_string(dir.path().join(PASSWORD)).unwrap(),
            password
        );
    }

    #[test]
    fn an_installation_with_people_keeps_its_own_accounts() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("navidrome")).unwrap();
        prepare(dir.path(), &me(dir.path()), false).unwrap();
        assert!(!dir.path().join(MANAGED).exists());
        assert!(dir.path().join(PASSWORD).exists());
        // With a Navidrome of its own there is no key and no folder for one.
        let dir = tempdir().unwrap();
        prepare(dir.path(), &me(dir.path()), true).unwrap();
        assert!(dir.path().join("data").exists());
        for absent in ["keys", "navidrome", "music"] {
            assert!(!dir.path().join(absent).exists());
        }
    }

    #[test]
    fn folders_of_somebody_else_are_told_and_not_changed() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("cache")).unwrap();
        fs::write(dir.path().join("cache/x"), "x").unwrap();
        let mine = me(dir.path());
        if mine.uid == 0 {
            return;
        }
        // As if the services ran as somebody else: only what exists is looked at.
        for (name, _, _) in FOLDERS {
            fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        create(&dir.path().join(PASSWORD), b"kept").unwrap();
        create(&dir.path().join(MANAGED), b"").unwrap();
        let other = Owner {
            uid: mine.uid + 1,
            gid: mine.gid,
        };
        let (created, foreign) = prepare(dir.path(), &other, false).unwrap();
        assert!(created.is_empty());
        assert!(foreign.contains(&dir.path().join("cache")));
        assert!(!foreign.contains(&dir.path().join("music")));
    }

    #[test]
    fn health_asks_the_server_and_nothing_else() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let serve = std::thread::spawn(move || {
            for status in ["200 OK", "503 Service Unavailable"] {
                let (mut c, _) = listener.accept().unwrap();
                let mut asked = [0; 512];
                let n = c.read(&mut asked).unwrap();
                assert!(asked[..n].starts_with(b"GET /health "));
                write!(c, "HTTP/1.1 {status}\r\ncontent-length: 0\r\n\r\n").unwrap();
            }
        });
        assert!(healthy(([0, 0, 0, 0], port).into()).unwrap());
        assert!(!healthy(([127, 0, 0, 1], port).into()).unwrap());
        serve.join().unwrap();
        assert!(healthy(([127, 0, 0, 1], port).into()).is_err());
    }
}

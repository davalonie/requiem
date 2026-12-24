//! Accounts, libraries and who owns each row. 0.X wrote an owner in three ways: the Navidrome id
//! (`music.db`, preferences), `nd:` and the id (jobs), and in its first versions the user name.
use super::{Options, Report, Result, Stop, refuse, source::Source};
use crate::access::Credential;
use fernet::Fernet;
use requiem_store::now_ms;
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::HashMap, fs, path::Path};

/// The key that opens the single sign-on credentials, checked against all of them.
pub(super) fn cipher(src: &Source, key: Option<&Path>, forget: bool) -> Result<Option<Fernet>> {
    let sealed: Vec<String> = src
        .requiem
        .prepare("SELECT credential FROM oidc_links")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if sealed.is_empty() || forget {
        return Ok(None);
    }
    let Some(key) = key else {
        return refuse(format!(
            "the key of {} single sign-on links is missing: restore credential.key, name it with --key, \
             or drop those links with --forget-oidc",
            sealed.len()
        ));
    };
    let Some(cipher) = Fernet::new(fs::read_to_string(key)?.trim()) else {
        return refuse(format!("{} is not a credential key", key.display()));
    };
    if !sealed.iter().any(|s| cipher.decrypt(s).is_ok()) {
        return refuse(format!(
            "{} does not open the saved credentials: it is not this installation's key",
            key.display()
        ));
    }
    Ok(Some(cipher))
}

pub(super) fn credential(cipher: &Fernet, sealed: &str) -> Option<(Vec<u8>, Credential)> {
    let plain = cipher.decrypt(sealed).ok()?;
    let credential = serde_json::from_slice(&plain).ok()?;
    Some((plain, credential))
}

/// How the administrator names the owner of a row that has none.
pub(super) const NOBODY: &str = "(none)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    Account(i64),
    /// Left out by decision of the administrator.
    Discarded,
    Unknown,
}

pub(super) struct People {
    /// Every form an owner may have, in lower case for names.
    forms: HashMap<String, i64>,
    /// Owners whose rows go to another account: the account's own rows come first.
    attached: HashMap<String, i64>,
    discarded: std::collections::BTreeSet<String>,
    /// The library of each account, and of each folder 0.X knew.
    pub(super) libraries: HashMap<i64, i64>,
    roots: HashMap<String, i64>,
    folders: HashMap<String, i64>,
}

/// A user as 0.X's sessions and links name them.
struct Seen {
    uid: String,
    name: String,
    library: Option<i64>,
    path: Option<String>,
}

fn name_form(name: &str) -> String {
    format!("name:{}", name.to_lowercase())
}
fn id_form(owner: &str) -> String {
    format!("id:{}", owner.strip_prefix("nd:").unwrap_or(owner))
}

fn library(dst: &Connection, navidrome: i64, name: &str, managed: bool) -> rusqlite::Result<i64> {
    dst.execute(
        "INSERT INTO libraries(navidrome_library_id,name,managed) VALUES(?,?,?)
         ON CONFLICT(navidrome_library_id) DO NOTHING",
        params![navidrome, name, managed],
    )?;
    dst.query_row(
        "SELECT id FROM libraries WHERE navidrome_library_id=?",
        [navidrome],
        |r| r.get(0),
    )
}

impl People {
    pub(super) fn read(
        src: &Source,
        dst: &Connection,
        options: &Options,
        cipher: Option<&Fernet>,
        report: &mut Report,
    ) -> Result<Self> {
        let mut people = Self {
            forms: HashMap::new(),
            attached: HashMap::new(),
            discarded: options.discard.iter().map(|o| id_form(o)).collect(),
            libraries: HashMap::new(),
            roots: HashMap::new(),
            folders: HashMap::new(),
        };
        // The newest session of each person first: it has the current name and library.
        let mut seen: Vec<Seen> = src
            .requiem
            .prepare(
                "SELECT user_id,username,library_id,library_path FROM sessions
                 WHERE user_id IS NOT NULL AND user_id<>'' ORDER BY expires_at DESC,rowid DESC",
            )?
            .query_map([], |r| {
                Ok(Seen {
                    uid: r.get(0)?,
                    name: r.get(1)?,
                    library: r.get(2)?,
                    path: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(cipher) = cipher {
            let mut q = src
                .requiem
                .prepare("SELECT user_id,credential FROM oidc_links ORDER BY rowid")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                if let Some((_, c)) = credential(cipher, &r.get::<_, String>(1)?) {
                    seen.push(Seen {
                        uid: r.get(0)?,
                        name: c.username,
                        library: None,
                        path: None,
                    });
                }
            }
        }
        let managed: i64 = src
            .music
            .query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))?;
        if managed > 0 {
            people.managed(src, dst, report)?;
        } else {
            people.external(src, dst, &seen, options, report)?;
        }
        // An earlier name still finds its account, unless somebody else has it now.
        for s in &seen {
            if let Some(&account) = people.forms.get(&id_form(&s.uid)) {
                people.forms.entry(name_form(&s.name)).or_insert(account);
                if let (Some(path), Some(&library)) = (&s.path, people.libraries.get(&account)) {
                    let path = path.trim_end_matches('/').to_owned();
                    people.roots.entry(path).or_insert(library);
                }
            }
        }
        for (owner, who) in &options.attach {
            let Some(account) = people.find(who) else {
                return refuse(format!("--attach: there is no account {who}"));
            };
            if people.find(owner).is_some() {
                return refuse(format!("--attach: {owner} already has an account"));
            }
            people.attached.insert(id_form(owner), account);
            report
                .notes
                .push(format!("the rows of {owner} went to {who}"));
        }
        report.accounts = dst.query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))?;
        Ok(people)
    }

    fn account(
        &mut self,
        dst: &Connection,
        (uid, name): (&str, &str),
        (role, state): (&str, &str),
        created_ms: i64,
    ) -> Result<i64> {
        let id = dst.query_row(
            "INSERT INTO accounts(navidrome_user_id,username,role,state,created_at_ms,updated_at_ms)
             VALUES(?,?,?,?,?,?) RETURNING id",
            params![uid, name, role, state, created_ms, created_ms],
            |r| r.get(0),
        )?;
        self.forms.insert(id_form(uid), id);
        self.forms.insert(name_form(name), id);
        Ok(id)
    }

    /// An installation that manages its accounts: 0.X lists them all.
    fn managed(&mut self, src: &Source, dst: &Connection, report: &mut Report) -> Result<()> {
        let mut q = src.music.prepare(
            "SELECT username,user_id,role,state,library_id,created FROM accounts ORDER BY created,rowid",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let name: String = r.get(0)?;
            let (role, state): (String, String) = (r.get(2)?, r.get(3)?);
            let Some(uid) = r.get::<_, Option<String>>(1)?.filter(|u| !u.is_empty()) else {
                report.notes.push(format!(
                    "the account {name} never got its Navidrome user, so it was not converted: create it again"
                ));
                continue;
            };
            let known = ["admin", "user"].contains(&role.as_str())
                && ["active", "disabled"].contains(&state.as_str());
            if !known {
                return refuse(format!(
                    "the account {name} has a role or state this program does not know ({role}, {state})"
                ));
            }
            let created: i64 = r.get(5)?;
            let id = self.account(dst, (&uid, &name), (&role, &state), created * 1000)?;
            match r.get::<_, Option<i64>>(4)? {
                Some(navidrome) => {
                    let library = library(dst, navidrome, &format!("{name} (privada)"), true)?;
                    self.give(dst, id, library, "owner")?;
                    self.folders.insert(uid, library);
                }
                None => report
                    .notes
                    .push(format!("the account {name} has no library yet")),
            }
        }
        Ok(())
    }

    fn give(&mut self, dst: &Connection, account: i64, library: i64, access: &str) -> Result<()> {
        dst.execute(
            "INSERT INTO account_libraries(account_id,library_id,access) VALUES(?,?,?)",
            params![account, library, access],
        )?;
        self.libraries.insert(account, library);
        Ok(())
    }

    /// An external Navidrome: 0.X keeps no list. People are those with a session, a link or rows
    /// under their id. Navidrome names them again, and lists their libraries, when they sign in.
    fn external(
        &mut self,
        src: &Source,
        dst: &Connection,
        seen: &[Seen],
        options: &Options,
        report: &mut Report,
    ) -> Result<()> {
        let now = now_ms();
        let elsewhere: Vec<String> = options.attach.iter().map(|(o, _)| id_form(o)).collect();
        for s in seen {
            if self.forms.contains_key(&id_form(&s.uid)) {
                continue;
            }
            // Another person may have taken a name since.
            let name = if self.forms.contains_key(&name_form(&s.name)) {
                &s.uid
            } else {
                &s.name
            };
            let id = self.account(dst, (&s.uid, name), ("user", "active"), now)?;
            if let Some(navidrome) = s.library {
                let folder = s.path.as_deref().and_then(|p| Path::new(p).file_name());
                let name = folder.map_or_else(
                    || format!("Library {navidrome}"),
                    |f| f.to_string_lossy().into_owned(),
                );
                let library = library(dst, navidrome, &name, false)?;
                self.give(dst, id, library, "read")?;
            }
        }
        let mut unnamed = 0;
        for (connection, table, column) in [
            (&src.music, "play_events", "owner"),
            (&src.music, "playlists", "owner"),
            (&src.music, "playlist_covers", "owner"),
            (&src.requiem, "music_preferences", "owner"),
            (&src.requiem, "playlist_imports", "owner"),
            (&src.requiem, "import_batches", "owner"),
            (&src.requiem, "manual_inbox", "owner"),
            (&src.requiem, "downloads", "username"),
            (&src.requiem, "oidc_links", "user_id"),
        ] {
            for owner in owners(connection, table, column)?.into_iter().flatten() {
                // Only downloads were ever kept under a user name.
                let is_id = column != "username" || owner.starts_with("nd:");
                let form = id_form(&owner);
                let uid = form.trim_start_matches("id:");
                if !is_id
                    || uid.is_empty()
                    || self.forms.contains_key(&form)
                    || self.discarded.contains(&form)
                    || elsewhere.contains(&form)
                {
                    continue;
                }
                self.account(dst, (uid, uid), ("user", "active"), now)?;
                unnamed += 1;
            }
        }
        if unnamed > 0 {
            report.notes.push(format!(
                "{unnamed} people without a session in 0.X are named by their Navidrome id until they sign in"
            ));
        }
        Ok(())
    }

    fn find(&self, owner: &str) -> Option<i64> {
        self.forms
            .get(&id_form(owner))
            .or_else(|| self.forms.get(&name_form(owner)))
            .copied()
    }

    pub(super) fn owner(&self, owner: Option<&str>) -> Owner {
        let owner = owner.unwrap_or(NOBODY);
        let form = id_form(owner);
        if let Some(id) = self
            .find(owner)
            .or_else(|| self.attached.get(&form).copied())
        {
            Owner::Account(id)
        } else if self.discarded.contains(&form) {
            Owner::Discarded
        } else {
            Owner::Unknown
        }
    }

    /// The owners of a table; those whose rows go to another account, last.
    pub(super) fn ordered(
        &self,
        c: &Connection,
        table: &str,
        column: &str,
    ) -> Result<Vec<(Option<String>, Owner)>> {
        let mut all: Vec<_> = owners(c, table, column)?
            .into_iter()
            .map(|o| {
                let who = self.owner(o.as_deref());
                (o, who)
            })
            .collect();
        all.sort_by_key(|(o, _)| {
            let form = id_form(o.as_deref().unwrap_or(NOBODY));
            (self.attached.contains_key(&form), form)
        });
        Ok(all)
    }

    /// The library a folder of 0.X belongs to.
    pub(super) fn library_at(&self, root: &str) -> Option<i64> {
        let root = root.trim_end_matches('/');
        let folder = Path::new(root).file_name().and_then(|f| f.to_str());
        self.roots
            .get(root)
            .or_else(|| self.folders.get(folder?))
            .copied()
    }

    /// A saved file relative to its library, as 1.0 keeps it: `Artist/Song.ext`.
    pub(super) fn relative(&self, path: &str) -> Option<String> {
        let known = self
            .roots
            .keys()
            .filter_map(|root| path.strip_prefix(root.as_str())?.strip_prefix('/'))
            .min_by_key(|rest| rest.len());
        let rest = match known {
            Some(rest) => rest.to_owned(),
            // 0.X always saved in the artist's folder, right inside the library.
            None => {
                let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
                parts.get(parts.len().checked_sub(2)?..)?.join("/")
            }
        };
        (!rest.is_empty() && !rest.split('/').any(|p| p == "..")).then_some(rest)
    }
}

fn owners(c: &Connection, table: &str, column: &str) -> Result<Vec<Option<String>>> {
    let mut q = c.prepare(&format!("SELECT DISTINCT {column} FROM {table} ORDER BY 1"))?;
    let all = q
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(all)
}

/// The link between a single sign-on identity and an account. Its credential was opened to check it and is
/// kept as it was sealed: 1.0 uses the same key and the same content.
pub(super) fn links(
    dst: &Connection,
    account: i64,
    (issuer, subject, sealed): (&str, &str, &str),
    cipher: &Fernet,
) -> std::result::Result<(), super::rows::Bad> {
    use super::rows::Bad;
    credential(cipher, sealed).ok_or(Bad::Row("unreadable credential"))?;
    let taken = dst
        .query_row(
            "SELECT 1 FROM oidc_links WHERE account_id=?",
            [account],
            |_| Ok(()),
        )
        .optional()
        .map_err(Bad::from)?;
    if taken.is_some() {
        return Err(Bad::Row("the account already has a link"));
    }
    dst.execute(
        "INSERT INTO oidc_links(issuer,subject,account_id,credential,credential_version) VALUES(?,?,?,?,1)",
        params![issuer, subject, account, sealed.as_bytes()],
    )?;
    Ok(())
}

impl From<Stop> for super::rows::Bad {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

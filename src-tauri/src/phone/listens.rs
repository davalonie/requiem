//! The listens that the server has not confirmed, kept on the phone. Requiem Core says what to do with each answer.

use std::path::PathBuf;

use serde_json::{Value, json};
use tauri_plugin_playback::contract::{AccountKey, Listen};
use tauri_plugin_playback::core::listens::{Delivery, Outbox};
use tauri_plugin_playback::live::Song;

use super::player::reference;
use crate::home::server::private;

pub struct Listens {
    file: PathBuf,
    outbox: Outbox<Value>,
    sending: bool,
    /// The last one could not be written: it is only in memory.
    unsaved: bool,
}

impl Listens {
    pub fn open(file: PathBuf) -> Self {
        let outbox = std::fs::read(&file)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Self {
            file,
            outbox,
            sending: false,
            unsaved: false,
        }
    }

    pub fn keep(&mut self, account: AccountKey, listen: &Listen, song: &Song) {
        let mut track = reference(&song.page).unwrap_or_default();
        track["duration"] = json!(listen.duration_ms.map(|ms| ms as f64 / 1_000.0));
        let event = json!({"id": listen.id, "track": track, "started_at": listen.started_at_ms / 1_000,
            "listened_seconds": listen.listened_ms as f64 / 1_000.0});
        let full = self.outbox.keep(account, listen.id.clone(), event).is_err();
        self.save();
        self.unsaved |= full;
    }

    fn save(&mut self) {
        let new = self.file.with_extension("new");
        let kept = serde_json::to_string(&self.outbox)
            .map_err(std::io::Error::from)
            .and_then(|text| private(&new, &text))
            .and_then(|()| std::fs::rename(&new, &self.file));
        self.unsaved = kept.is_err();
    }

    /// The next one to send. None while another is on its way.
    pub fn next(&mut self, account: &AccountKey) -> Option<(String, Value)> {
        if self.sending {
            return None;
        }
        let next = self.outbox.next(account)?;
        self.sending = true;
        Some((next.id.clone(), next.event.clone()))
    }

    /// True: go on with the next one.
    pub fn answered(
        &mut self,
        account: &AccountKey,
        id: &str,
        status: Option<u16>,
        said: &Value,
    ) -> bool {
        self.sending = false;
        let conflict = said["detail"] == "event id already used with different content";
        let go_on = self
            .outbox
            .settle(account, id, Delivery::of(status, conflict));
        if go_on {
            self.save();
        }
        go_on
    }

    pub fn problem(&self) -> bool {
        self.unsaved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::from_value;

    #[test]
    fn a_listen_waits_for_its_answer_also_after_closing_the_app() {
        let file = std::env::temp_dir().join(format!("requiem-listens-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let ana = AccountKey::new("ana");
        let listen: Listen = from_value(json!({"id": "1", "account": "ana", "entryId": "e1", "startedAtMs": 5_000, "listenedMs": 31_500,
            "track": {"source": "navidrome", "id": "a", "title": "A", "artist": "Mar"}, "durationMs": 60_000}))
        .unwrap();
        let song = Song {
            track: listen.track.clone(),
            page: json!({"id": "a", "title": "A", "artist": "Mar"}),
        };
        let mut listens = Listens::open(file.clone());
        listens.keep(ana.clone(), &listen, &song);
        let (id, event) = listens.next(&ana).unwrap();
        assert_eq!(event["track"]["source_id"], "a");
        assert_eq!(
            (&event["started_at"], &event["listened_seconds"]),
            (&json!(5), &json!(31.5))
        );
        assert!(listens.next(&ana).is_none(), "one at a time");
        assert!(!listens.answered(&ana, &id, None, &Value::Null));

        let mut listens = Listens::open(file.clone());
        assert!(listens.next(&AccountKey::new("berta")).is_none());
        let again = listens.next(&ana).unwrap();
        assert_eq!(again, (id.clone(), event));
        assert!(listens.answered(&ana, &id, Some(201), &Value::Null));
        assert!(Listens::open(file.clone()).next(&ana).is_none());
        std::fs::remove_file(file).unwrap();
    }
}

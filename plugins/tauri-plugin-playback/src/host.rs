//! The session and the player behind it.

use requiem_contract::{
    AccountKey, Ack, Action, CommandEnvelope, Input, PlayerEventEnvelope, SessionId, Snapshot,
};
use requiem_core::sim::SimPlayer;
use requiem_core::{Config, Rules, Session};

pub struct Host {
    core: Session,
    player: SimPlayer,
}

impl Host {
    pub fn new(now_ms: u64) -> Self {
        let session_id = SessionId::new(format!("app-{now_ms:x}"));
        Self {
            core: Session::new(Config {
                session_id: session_id.clone(),
                // Nobody has signed in yet: an account of its own, which no server knows.
                account: AccountKey::new("signed-out"),
                seed: now_ms,
                capabilities: Default::default(),
                rules: Rules::default(),
            }),
            player: SimPlayer::new(session_id, now_ms),
        }
    }

    pub fn snapshot(&mut self, now_ms: u64) -> Snapshot {
        self.catch_up(now_ms);
        self.core.snapshot().clone()
    }

    /// The answer, and the revision before and after it.
    pub fn command(&mut self, envelope: CommandEnvelope, now_ms: u64) -> (Ack, u64, u64) {
        self.catch_up(now_ms);
        let before = self.core.snapshot().revision;
        let out = self.core.handle(Input::Command { envelope });
        self.run(&out.actions);
        let ack = out.ack.expect("Core answers every command");
        (ack, before, self.core.snapshot().revision)
    }

    /// The simulated engine plays while nobody asks. The clock of the device may go back; the player's does not.
    fn catch_up(&mut self, now_ms: u64) {
        let mut left = now_ms.saturating_sub(self.player.now_ms);
        while left > 0 {
            // The player stops at the end of a song: with one long step the next one would lose the rest of it.
            let step = if self.player.playing_track().is_some() {
                left.min(1_000)
            } else {
                left
            };
            let events = self.player.advance(step);
            self.hear(events);
            left -= step;
        }
    }

    fn run(&mut self, actions: &[Action]) {
        let events = self.player.apply(actions);
        self.hear(events);
    }

    fn hear(&mut self, events: Vec<PlayerEventEnvelope>) {
        for envelope in events {
            let out = self.core.handle(Input::Player { envelope });
            self.run(&out.actions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use requiem_contract::{
        CONTRACT_VERSION, Command, CommandId, Origin, Outcome, PlaybackState, Source, Track,
    };

    fn envelope(host: &Host, id: &str, command: Command) -> CommandEnvelope {
        CommandEnvelope {
            version: CONTRACT_VERSION,
            session_id: host.core.snapshot().session_id.clone(),
            command_id: CommandId::new(id),
            origin: Origin::Ui,
            base_revision: None,
            at_ms: 0,
            command,
        }
    }

    #[test]
    fn a_queue_goes_on_while_no_window_asks() {
        let mut host = Host::new(1_000);
        let tracks = ["a", "b"].map(|id| Track {
            source: Source::Navidrome,
            id: id.into(),
            title: id.into(),
            artist: "Mar".into(),
            album: None,
            duration_ms: Some(60_000),
        });
        let play = Command::ReplaceQueue {
            tracks: tracks.to_vec(),
            start_index: 0,
            position_ms: 0,
            context: None,
            play: true,
        };
        let (ack, before, after) = host.command(envelope(&host, "c1", play), 1_000);
        assert!(matches!(ack.outcome, Outcome::Applied));
        assert!(after > before);
        let later = host.snapshot(91_000);
        assert_eq!(later.playback, PlaybackState::Playing);
        assert_eq!(later.current.as_ref(), Some(&later.entries[1].entry_id));
        assert_eq!(later.position_ms, 30_000);
        // The clock of the device goes back: nothing is played again.
        assert_eq!(host.snapshot(5_000).position_ms, 30_000);
    }
}

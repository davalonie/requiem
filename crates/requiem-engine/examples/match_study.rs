//! Metadata part of the matching study (#93): how many choices Requiem makes alone, and how many
//! are wrong, with and without ISRCs. It asks the matcher imports use about the cases of
//! `tests/matching/corpus.json`, whose truth is MusicBrainz's (`tools/lab/match_corpus.py`).
//!
//! ```text
//! cargo run --release -p requiem-engine --example match_study -- tests/matching/corpus.json
//! ```

use requiem_engine::matching::{Recording, rank};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

/// How the ISRCs in the tags of each file are used.
#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// Not at all: YouTube Music gives none, and 0.X left out those of the library.
    Metadata,
    /// Both ways: the same one decides, and a different one rules the file out.
    Both,
    /// Only the same one says something, as imports do.
    Equal,
}

/// Which of its ISRCs the file of a recording carries, when it has several.
#[derive(Clone, Copy, PartialEq)]
enum Tag {
    /// Any of them, whatever the import asks for.
    Any,
    /// The one the import asks for: the best that can happen.
    Wanted,
}

struct Corpus<'a> {
    tracks: &'a [Value],
    acoustids: &'a Value,
}
impl Corpus<'_> {
    fn field(&self, track: usize, column: usize) -> &Value {
        &self.tracks[track][column]
    }
    fn text(&self, track: usize, column: usize) -> String {
        self.field(track, column).as_str().unwrap_or("").to_owned()
    }
    fn list(&self, track: usize, column: usize) -> Vec<&str> {
        self.field(track, column)
            .as_array()
            .map(|l| l.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }
    /// One of the recording's ISRCs: which one depends on the track, not on the recording.
    fn isrc(&self, track: usize) -> Option<String> {
        let all = self.list(track, 6);
        (!all.is_empty()).then(|| all[track % all.len()].to_owned())
    }
    fn acoustids(&self, track: usize) -> BTreeSet<&str> {
        self.acoustids[self.text(track, 0)]
            .as_array()
            .map(|l| l.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }
    /// The song an import asks for, as an export writes it: every name separated by commas.
    fn wanted(&self, track: usize) -> Recording {
        Recording {
            source: "file".into(),
            title: self.text(track, 1),
            artist: self.list(track, 2).join(", "),
            album: self.text(track, 4),
            duration: self.field(track, 5).as_f64().map(|ms| ms / 1000.0),
            isrc: self.isrc(track),
            ..Recording::default()
        }
    }
    /// A file of a library, whose length Navidrome cuts to whole seconds. The import uses the
    /// nearest length the cut one may stand for.
    fn candidate(&self, track: usize, asked: &Recording, stage: Stage, tag: Tag) -> Recording {
        let wanted = asked.duration.unwrap_or(0.0);
        let same = |isrc: &&str| Some(*isrc) == asked.isrc.as_deref();
        let carried = match tag {
            Tag::Wanted if self.list(track, 6).iter().any(same) => asked.isrc.clone(),
            _ => self.isrc(track),
        };
        let whole = (self.field(track, 5).as_f64().unwrap_or(0.0) / 1000.0).trunc();
        Recording {
            source: "navidrome".into(),
            source_id: track.to_string(),
            title: self.text(track, 1),
            artist: self.text(track, 3),
            album: self.text(track, 4),
            duration: Some(wanted.max(whole).min(whole + 0.999)),
            isrc: carried.filter(|i| match stage {
                Stage::Metadata => false,
                Stage::Both => true,
                Stage::Equal => same(&i.as_str()),
            }),
            recording_mbid: None,
        }
    }
}

#[derive(Default)]
struct Count {
    cases: u32,
    right: u32,
    wrong: u32,
    /// Another recording that MusicBrainz does not tell apart from the one asked for: the same
    /// title, artist, version and note. Most are the same one entered twice.
    unclear: u32,
    asked: u32,
    /// Asked, and it could not have been otherwise: the recording is not among the candidates.
    asked_rightly: u32,
    wrong_kinds: BTreeMap<String, u32>,
}
impl Count {
    fn json(&self) -> Value {
        json!({"cases": self.cases, "right": self.right, "wrong": self.wrong, "unclear": self.unclear,
               "asked": self.asked, "askedRightly": self.asked_rightly, "wrongKinds": self.wrong_kinds})
    }
}

fn percentile(values: &mut [f64], q: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * q).round() as usize]
}

fn main() {
    let path = std::env::args().nth(1).expect("the corpus");
    let corpus: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("readable")).expect("JSON");
    let data = Corpus {
        tracks: corpus["tracks"].as_array().expect("tracks"),
        acoustids: &corpus["acoustids"],
    };
    let index = |v: &Value| v.as_u64().expect("a track") as usize;
    let mut report = serde_json::Map::new();
    let mut undecided: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    for (name, stage, tag) in [
        ("metadata", Stage::Metadata, Tag::Any),
        ("isrcBothWays, any", Stage::Both, Tag::Any),
        ("isrcBothWays, wanted", Stage::Both, Tag::Wanted),
        ("isrcEqual, any", Stage::Equal, Tag::Any),
        ("isrcEqual, wanted", Stage::Equal, Tag::Wanted),
    ] {
        let mut counts: BTreeMap<String, Count> = BTreeMap::new();
        let mut times = Vec::new();
        for case in corpus["cases"].as_array().expect("cases") {
            let half = corpus["artists"][case["artist"].as_str().unwrap_or("")]["set"]
                .as_str()
                .unwrap_or("");
            let (wanted, right) = (index(&case["wanted"]), index(&case["right"]));
            let others: Vec<usize> = case["others"]
                .as_array()
                .map(|l| l.iter().map(index).collect())
                .unwrap_or_default();
            let asked = data.wanted(wanted);
            for present in [true, false] {
                if !present && others.is_empty() {
                    continue;
                }
                let candidates: Vec<Recording> = others
                    .iter()
                    .copied()
                    .chain(present.then_some(right))
                    .map(|t| data.candidate(t, &asked, stage, tag))
                    .collect();
                let begin = Instant::now();
                let ranked = rank(&asked, &candidates);
                times.push(begin.elapsed().as_secs_f64() * 1e6);
                let chosen: Option<usize> = ranked.selected.map(|i| {
                    ranked.candidates[i]
                        .recording
                        .source_id
                        .parse()
                        .expect("id")
                });
                let group = match (present, others.is_empty()) {
                    (true, false) => "with namesakes",
                    (true, true) => "alone",
                    (false, _) => "only namesakes",
                };
                let count = counts.entry(format!("{half}, {group}")).or_default();
                count.cases += 1;
                match chosen {
                    None => {
                        count.asked += 1;
                        count.asked_rightly += u32::from(!present);
                        if present && name == "isrcEqual, wanted" && !others.is_empty() {
                            undecided.push((wanted, right, others.clone()));
                        }
                    }
                    Some(track) if data.text(track, 0) == data.text(wanted, 0) => count.right += 1,
                    Some(track)
                        if [2, 7, 8]
                            .iter()
                            .all(|c| data.field(track, *c) == data.field(wanted, *c)) =>
                    {
                        count.unclear += 1;
                    }
                    Some(track) => {
                        count.wrong += 1;
                        let kinds = |t| data.list(t, 7).join("+");
                        let label = format!("«{}» for «{}»", kinds(track), kinds(wanted));
                        *count.wrong_kinds.entry(label).or_default() += 1;
                    }
                }
            }
        }
        let stages: serde_json::Map<String, Value> =
            counts.iter().map(|(k, c)| (k.clone(), c.json())).collect();
        report.insert(
            name.into(),
            json!({"counts": stages, "rankMicroseconds":
                   [percentile(&mut times, 0.5).round(), percentile(&mut times, 0.95).round()]}),
        );
    }
    // The most AcoustID could add to what is still undecided, if every fingerprint were found:
    // it names the recording only when the right file has an AcoustID no other candidate shares.
    let mut acoustid =
        json!({"undecided": undecided.len(), "unknown": 0, "shared": 0, "decided": 0});
    for (_, right, others) in &undecided {
        let own = data.acoustids(*right);
        let shared = others.iter().any(|o| !data.acoustids(*o).is_disjoint(&own));
        let key = match (own.is_empty(), shared) {
            (true, _) => "unknown",
            (_, true) => "shared",
            _ => "decided",
        };
        acoustid[key] = json!(acoustid[key].as_u64().unwrap_or(0) + 1);
    }
    report.insert("acoustidAtBest".into(), acoustid);
    let recordings: BTreeSet<String> = (0..data.tracks.len()).map(|t| data.text(t, 0)).collect();
    let with_isrc: BTreeSet<String> = (0..data.tracks.len())
        .filter(|t| !data.list(*t, 6).is_empty())
        .map(|t| data.text(t, 0))
        .collect();
    report.insert(
        "coverage".into(),
        json!({"recordings": recordings.len(), "withIsrc": with_isrc.len()}),
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&Value::Object(report)).expect("JSON")
    );
}

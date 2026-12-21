//! The Rust matcher answers as 0.X's: `matching_cases.json` holds what
//! `middleware/homelab/matcher.py` returned for each case (written by `matching_cases.py`).

use requiem_engine::matching::{Recording, rank, ratio};
use serde_json::Value;

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_owned()
}

fn recording(v: &Value) -> Recording {
    Recording {
        source: text(v, "source"),
        source_id: text(v, "source_id"),
        title: text(v, "title"),
        artist: text(v, "artist"),
        album: text(v, "album"),
        duration: v["duration"].as_f64(),
        isrc: v["isrc"].as_str().map(str::to_owned),
        recording_mbid: v["recording_mbid"].as_str().map(str::to_owned),
    }
}

#[test]
fn ranks_as_0x() {
    let data: Value =
        serde_json::from_str(include_str!("matching_cases.json")).expect("cases parse");
    let cases = data["cases"].as_array().unwrap();
    assert!(cases.len() >= 30);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let wanted = recording(&case["wanted"]);
        let candidates: Vec<Recording> = case["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(recording)
            .collect();
        let ranked = rank(&wanted, &candidates);
        let expected = case["ranked"].as_array().unwrap();
        assert_eq!(ranked.candidates.len(), expected.len(), "{name}: count");
        for (got, want) in ranked.candidates.iter().zip(expected) {
            assert_eq!(
                got.recording.source_id,
                text(want, "source_id"),
                "{name}: order"
            );
            assert_eq!(got.score, want["score"].as_f64().unwrap(), "{name}: score");
            let reasons: Vec<&str> = want["reasons"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap())
                .collect();
            assert_eq!(got.reasons, reasons, "{name}: reasons");
            assert_eq!(
                got.title_exact,
                want["title_exact"].as_bool().unwrap(),
                "{name}"
            );
            assert_eq!(
                got.credits.as_str(),
                text(want, "credits"),
                "{name}: credits"
            );
            assert_eq!(
                got.close_duration,
                want["close_duration"].as_bool().unwrap(),
                "{name}"
            );
            assert_eq!(
                got.artist_spacing,
                want["artist_spacing"].as_bool().unwrap(),
                "{name}"
            );
            assert_eq!(
                got.artist_conjunction,
                want["artist_conjunction"].as_bool().unwrap(),
                "{name}"
            );
            assert_eq!(
                got.title_garbled,
                want["title_garbled"].as_bool().unwrap(),
                "{name}"
            );
            assert_eq!(got.evidence, want["evidence"].as_str(), "{name}: evidence");
        }
        let selected = ranked
            .selected
            .map(|i| ranked.candidates[i].recording.source_id.as_str());
        assert_eq!(selected, case["selected"].as_str(), "{name}: selected");
        assert_eq!(
            ranked.choice_reason,
            case["choiceReason"].as_str(),
            "{name}: choice reason"
        );
    }
}

#[test]
fn ratio_is_difflibs_on_long_sequences() {
    let data: Value =
        serde_json::from_str(include_str!("matching_cases.json")).expect("cases parse");
    for case in data["ratios"].as_array().unwrap() {
        let (a, b) = (text(case, "a"), text(case, "b"));
        assert_eq!(
            ratio(&a, &b),
            case["ratio"].as_f64().unwrap(),
            "{} vs {} chars",
            a.len(),
            b.len()
        );
    }
}

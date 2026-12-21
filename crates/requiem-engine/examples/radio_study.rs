//! Applies the engine to the provider answers measured on 21-12-2026 (#86):
//! `cargo run -p requiem-engine --example radio_study -- runtime/provider-study/rust-2026-12-21.json`
//!
//! For every seed it builds an artist radio from the first medium LB Radio run, with the
//! similar artists as context, and prints which artists the context rule keeps and leaves out,
//! and where the 20 chosen songs come from. Nothing is fetched: the file holds the answers.
//! The provider layer does not resolve an area to its country yet; the table below covers
//! the areas of this sample, as the study did by hand.

use requiem_engine::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn country(area: &str) -> Option<&'static str> {
    Some(match area {
        "Spain"
        | "Madrid"
        | "Canarias"
        | "Catalunya"
        | "Gandia"
        | "Las Palmas de Gran Canaria"
        | "Barcelona"
        | "Elche"
        | "Burgos"
        | "Valencia"
        | "Galicia"
        | "Granada"
        | "Comunidad Valenciana"
        | "Sevilla"
        | "Murcia"
        | "Cambados" => "ES",
        "United States" | "Miami" | "New York" | "Atlanta" | "Indiana" | "Weston" | "San Ramon" => {
            "US"
        }
        "United Kingdom" | "England" | "Scotland" | "Bristol" | "London" => "GB",
        "Puerto Rico" => "PR",
        "Colombia" | "Medellín" => "CO",
        "Argentina" | "Buenos Aires" => "AR",
        "Mexico" | "Ciudad de México" | "Monterrey" | "Hermosillo" | "Culiacán" => "MX",
        "France" => "FR",
        "Canada" | "Toronto" | "Smithers" => "CA",
        "Venezuela" => "VE",
        "Ireland" => "IE",
        "Chile" => "CL",
        "Cuba" => "CU",
        _ => return None,
    })
}

fn main() {
    let path = std::env::args().nth(1).expect("the study report");
    let report: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut out = Vec::new();
    for seed in report["seeds"].as_array().unwrap() {
        let chosen = &seed["identity"]["chosen"];
        let me = Artist {
            name: chosen["name"].as_str().unwrap().into(),
            mbid: chosen["mbid"].as_str().map(Into::into),
            country: chosen["country"].as_str().map(Into::into),
        };
        let infos: BTreeMap<&str, &Value> = seed["recordings"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| (r["mbid"].as_str().unwrap(), r))
            .collect();
        let areas: BTreeMap<&str, &str> = infos
            .values()
            .flat_map(|r| r["artists"].as_array().into_iter().flatten())
            .filter_map(|a| Some((a["mbid"].as_str()?, a["area"].as_str()?)))
            .collect();
        let artist_of = |mbid: &str, name: &str| Artist {
            name: name.into(),
            mbid: Some(mbid.into()),
            country: areas.get(mbid).and_then(|a| country(a)).map(Into::into),
        };
        let similar = seed["similar"]["value"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let best = similar
            .iter()
            .filter_map(|a| a["score"].as_f64())
            .fold(0.0, f64::max);
        let mut related: Vec<Related> = similar
            .iter()
            .map(|a| Related {
                artist: artist_of(a["mbid"].as_str().unwrap(), a["name"].as_str().unwrap()),
                seed: 0,
                via: Via::Similar,
                score: a["score"].as_f64().unwrap() / best,
            })
            .collect();
        let run = seed["radio"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["mode"] == "medium")
            .unwrap();
        let mut candidates = Vec::new();
        for r in run["recordings"].as_array().into_iter().flatten() {
            let (mbid, name) = (
                r["artist"].as_str().unwrap(),
                r["artistName"].as_str().unwrap(),
            );
            related.push(Related {
                artist: artist_of(mbid, name),
                seed: 0,
                via: Via::Radio,
                score: 0.0,
            });
            let Some(info) = infos.get(r["recording"].as_str().unwrap()) else {
                continue;
            };
            candidates.push(Candidate {
                track: TrackRef::new("youtube", r["recording"].as_str().unwrap()),
                title: info["title"].as_str().unwrap().into(),
                credit: info["credit"].as_str().unwrap().into(),
                artists: info["artists"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| artist_of(a["mbid"].as_str().unwrap(), a["name"].as_str().unwrap()))
                    .collect(),
                recording: Some(r["recording"].as_str().unwrap().into()),
                isrc: None,
                duration_ms: info["lengthMs"].as_u64(),
            });
        }
        let request = |size| Request {
            seeds: vec![me.clone()],
            seed_track: None,
            related: related.clone(),
            candidates: candidates.clone(),
            profile: Profile::Balanced,
            size,
            exclude: Vec::new(),
            sources: vec!["youtube".into()],
            blocks: Blocks::default(),
            session: Vec::new(),
            now_ms: 1_766_300_000_000,
            seed: 21,
        };
        let credit = |t: &TrackRef| {
            let c = candidates.iter().find(|c| &c.track == t).unwrap();
            (
                c.credit.clone(),
                c.artists.first().and_then(|a| a.country.clone()),
            )
        };
        let all = select(&request(MAX_SIZE), &Taste::default());
        let kept: BTreeSet<String> = all.picks.iter().map(|p| credit(&p.track).0).collect();
        let left_out: BTreeSet<String> = candidates
            .iter()
            .map(|c| c.credit.clone())
            .filter(|c| !kept.contains(c))
            .collect();
        let twenty = select(&request(20), &Taste::default());
        let countries: Vec<Option<String>> =
            twenty.picks.iter().map(|p| credit(&p.track).1).collect();
        out.push(json!({
            "seed": me.name,
            "candidates": candidates.len(),
            "dropped": all.dropped,
            "keptArtists": kept,
            "leftOutArtists": left_out,
            "picks": twenty.picks.len(),
            "picksFromSeedCountry": countries.iter().filter(|c| c.as_deref() == me.country.as_deref()).count(),
            "picksWithoutCountry": countries.iter().filter(|c| c.is_none()).count(),
            "artists": twenty.picks.iter().map(|p| credit(&p.track).0).collect::<Vec<_>>(),
        }));
    }
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}

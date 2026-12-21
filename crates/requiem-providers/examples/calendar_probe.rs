//! Reads the iTunes Search API through the broker the server will use (#89): which store profiles carry
//! each seed's name and which releases each one lists, metadata only. `tools/lab/calendar_study.py` measures
//! the same with Python; this probe checks that the Rust adapter reads the real answers the same way.
//!
//! ```sh
//! cargo run -p requiem-providers --example calendar_probe -- runtime/provider-study/calendar-rust.json [es]
//! ```

mod support;

use std::time::Instant;

use requiem_providers::*;
use serde_json::{Value, json};
use support::{Net, Study, USER_AGENT};

const SEEDS: [&str; 8] = [
    "C. Tangana",
    "Recycled J",
    "Natos y Waor",
    "Nach",
    "Delaossa",
    "Hard GZ",
    "Kase.O",
    "Nirvana",
];

fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args
        .next()
        .expect("usage: calendar_probe <out.json> [storefront]");
    let storefront = Storefront::parse(&args.next().unwrap_or_else(|| "es".into()))
        .expect("a two-letter storefront");
    let mut study = Study {
        broker: Broker::new(Settings::new(USER_AGENT)),
        net: Net {
            agent: support::agent(),
            capability: Capability::StoreArtists,
            calls: Vec::new(),
        },
        clock: Instant::now(),
        user: UserChoice::default(),
    };
    let mut seeds = Vec::new();
    for name in SEEDS {
        eprintln!("· {name}");
        let found = study.ask(
            Capability::StoreArtists,
            Query::StoreArtistName {
                name: name.into(),
                storefront: storefront.clone(),
            },
        );
        let exact: Vec<StoreArtist> = match found.answer() {
            Some(Answer::StoreArtists(list)) => list
                .iter()
                .filter(|a| fold(&a.name) == fold(name))
                .cloned()
                .collect(),
            _ => vec![],
        };
        let profiles: Vec<Value> = exact
            .iter()
            .map(|artist| {
                let page = study.ask(
                    Capability::ReleaseCalendar,
                    Query::StoreArtist {
                        id: artist.id,
                        storefront: storefront.clone(),
                    },
                );
                json!({"artist": artist, "resolution": serde_json::to_value(&page.resolution).ok(), "fromCache": page.from_cache})
            })
            .collect();
        seeds.push(json!({"name": name, "candidates": found.answer(), "profiles": profiles}));
    }
    let report = json!({"storefront": storefront, "seeds": seeds, "requests": study.net.calls});
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap() + "\n").unwrap();
    eprintln!("→ {out}");
}

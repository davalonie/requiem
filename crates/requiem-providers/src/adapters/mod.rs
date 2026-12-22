//! One adapter per service: it builds the request for a query it serves and parses a successful body.
//! Status codes, timeouts, quotas and cache are handled once, in the broker.

mod coverart;
mod itunes;
mod listenbrainz;
mod musicbrainz;
mod wikimedia;

pub use coverart::CoverArtArchive;
pub use itunes::{ItunesSearch, LOOKUP_LIMIT};
pub use listenbrainz::{ListenBrainz, ListenBrainzLabs, RECORDINGS_PER_REQUEST};
pub use musicbrainz::MusicBrainz;
pub use wikimedia::{Wikidata, WikimediaCommons};

use serde_json::Value;

use crate::contract::{Answer, Capability, Mbid, ProviderId, Query, WikidataId};

/// A success status whose body lacks the documented shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed;

pub trait Adapter: Send + Sync {
    fn id(&self) -> ProviderId;
    /// Path and query after `https://<host>`, or `None` when this provider does not serve the query.
    fn path(&self, capability: Capability, query: &Query) -> Option<String>;
    /// `Ok(None)`: the provider knows nothing. `Err(Malformed)`: the body lacks the documented shape.
    fn parse(
        &self,
        capability: Capability,
        query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed>;
}

/// Every adapter, in no particular order: the broker's priorities decide.
pub fn all() -> Vec<Box<dyn Adapter>> {
    vec![
        Box::new(MusicBrainz),
        Box::new(ListenBrainz),
        Box::new(ListenBrainzLabs),
        Box::new(CoverArtArchive),
        Box::new(Wikidata),
        Box::new(WikimediaCommons),
        Box::new(ItunesSearch),
    ]
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn mbid(value: &Value) -> Option<Mbid> {
    value.as_str().and_then(Mbid::parse)
}

fn wikidata_from_links<'a>(links: impl Iterator<Item = &'a str>) -> Option<WikidataId> {
    links
        .filter(|l| l.contains("wikidata.org/"))
        .find_map(WikidataId::parse)
}

fn names(list: &Value, key: &str) -> Vec<String> {
    let mut out: Vec<(i64, String)> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t["count"].as_i64().unwrap_or(0), text(&t[key])?)))
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    out.into_iter().map(|(_, n)| n).collect()
}

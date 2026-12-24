//! Cover Art Archive: front cover of a release group. <https://musicbrainz.org/doc/Cover_Art_Archive/API>.
//! 404 means no cover. Images are submitted by MusicBrainz editors; their reuse terms are not stated
//! per image, so Requiem shows them like any player does and never redistributes them.

use serde_json::Value;

use super::{Adapter, Malformed, text};
use crate::contract::{Answer, Capability, ProviderId, Query};

pub struct CoverArtArchive;

impl Adapter for CoverArtArchive {
    fn id(&self) -> ProviderId {
        ProviderId::CoverArtArchive
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        match (capability, query) {
            (Capability::CoverArt, Query::ReleaseGroup(id)) => {
                Some(format!("/release-group/{}", id.as_str()))
            }
            _ => None,
        }
    }

    fn parse(
        &self,
        _capability: Capability,
        _query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed> {
        let images = body["images"].as_array().ok_or(Malformed)?;
        let front = images
            .iter()
            .find(|i| i["front"].as_bool() == Some(true))
            .and_then(|i| {
                text(&i["thumbnails"]["500"])
                    .or_else(|| text(&i["thumbnails"]["large"]))
                    .or_else(|| text(&i["image"]))
            });
        Ok(front.map(|front| Answer::Cover { front }))
    }
}

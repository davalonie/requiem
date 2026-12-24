//! Artist photos with a stated licence (#51): the image (P18) of the artist's Wikidata item, then the
//! file's licence, author and thumbnail from Wikimedia Commons.

use serde_json::Value;

use super::{Adapter, Malformed, text};
use crate::contract::{Answer, Capability, LicensedImage, ProviderId, Query};
use crate::http::encode;

pub struct Wikidata;
pub struct WikimediaCommons;

impl Adapter for Wikidata {
    fn id(&self) -> ProviderId {
        ProviderId::Wikidata
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        match (capability, query) {
            (Capability::ArtistImage, Query::WikidataImage(id)) => Some(format!(
                "/w/api.php?action=wbgetclaims&entity={}&property=P18&format=json",
                id.as_str()
            )),
            _ => None,
        }
    }

    fn parse(
        &self,
        _capability: Capability,
        _query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed> {
        let claims = body["claims"].as_object().ok_or(Malformed)?;
        let file = claims
            .get("P18")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find_map(|c| text(&c["mainsnak"]["datavalue"]["value"]));
        Ok(file.map(Answer::ImageFile))
    }
}

/// Licences that allow showing the image with attribution.
fn reusable(license: &str) -> bool {
    let l = license.to_ascii_lowercase();
    l == "public domain"
        || l.starts_with("cc0")
        || l.starts_with("pd")
        || (l.starts_with("cc by") && !l.contains("nc") && !l.contains("nd"))
}

/// The visible text of Commons' author field, which is HTML.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Adapter for WikimediaCommons {
    fn id(&self) -> ProviderId {
        ProviderId::WikimediaCommons
    }

    fn path(&self, capability: Capability, query: &Query) -> Option<String> {
        match (capability, query) {
            (Capability::ArtistImage, Query::CommonsFile(name)) if !name.trim().is_empty() => {
                Some(format!(
                    "/w/api.php?action=query&titles={}&prop=imageinfo&iiprop=url%7Cextmetadata&iiurlwidth=500\
                 &iiextmetadatafilter=LicenseShortName%7CLicenseUrl%7CArtist%7CAttributionRequired&format=json",
                    encode(&format!("File:{}", name.trim()))
                ))
            }
            _ => None,
        }
    }

    fn parse(
        &self,
        _capability: Capability,
        query: &Query,
        body: &Value,
    ) -> Result<Option<Answer>, Malformed> {
        let pages = body["query"]["pages"].as_object().ok_or(Malformed)?;
        let Some(page) = pages.values().next() else {
            return Ok(None);
        };
        let Some(info) = page["imageinfo"].as_array().and_then(|l| l.first()) else {
            return Ok(None);
        };
        let meta = &info["extmetadata"];
        let license = text(&meta["LicenseShortName"]["value"]);
        let Some(thumbnail) = text(&info["thumburl"]).or_else(|| text(&info["url"])) else {
            return Ok(None);
        };
        let file = match query {
            Query::CommonsFile(name) => name.clone(),
            _ => String::new(),
        };
        Ok(Some(Answer::Image(LicensedImage {
            file,
            thumbnail,
            page: text(&info["descriptionurl"]).unwrap_or_default(),
            reusable: license.as_deref().is_some_and(reusable),
            license,
            license_url: text(&meta["LicenseUrl"]["value"]),
            author: meta["Artist"]["value"]
                .as_str()
                .map(plain)
                .filter(|a| !a.is_empty()),
            attribution_required: meta["AttributionRequired"]["value"].as_str() != Some("false"),
        })))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_free_licences_are_reusable() {
        for ok in [
            "CC BY-SA 4.0",
            "CC BY 2.0",
            "CC0",
            "Public domain",
            "PD-self",
        ] {
            assert!(super::reusable(ok), "{ok}");
        }
        for no in [
            "CC BY-NC 2.0",
            "CC BY-NC-SA 3.0",
            "CC BY-ND 4.0",
            "Fair use",
        ] {
            assert!(!super::reusable(no), "{no}");
        }
        assert_eq!(super::plain("<a href=\"x\">Pedro <b>J</b></a> "), "Pedro J");
    }
}

//! A free photo from Wikimedia Commons, for the artists YouTube Music has none of.
//!
//! - **Who it is.** The MusicBrainz id the files carry, or a MusicBrainz artist with that name and
//!   one of the titles this person has ([`home::identify`]).
//! - **Which photo.** The one of the artist's Wikidata item, only with a licence that allows
//!   showing it. Author, licence and page go with it.
use super::*;
use crate::providers::Lookup;
use requiem_providers::{Answer, Capability, LicensedImage, Mbid, Query};

const PATIENCE: Duration = Duration::from_secs(20);

/// The subject of the artist's photo, kept by now; `None` when there is none or it is not clear
/// who the artist is. `Err` when a provider did not answer: nothing is learned.
pub(super) async fn look(s: &App, wanted: &Wanted) -> std::result::Result<Option<String>, Why> {
    let account = wanted.account;
    let seed = home::identify(s, account, &wanted.who).await;
    if let Some(why) = seed.trouble {
        return Err(why);
    }
    let identified = seed.mbid.filter(|_| seed.status == "identified");
    let Some(mbid) = identified.as_deref().and_then(Mbid::parse) else {
        return Ok(None);
    };
    let subject = format!("{MUSICBRAINZ}{}", mbid.as_str());
    if let Some(known) = kept(s, &subject).await {
        return Ok(known.then_some(subject));
    }
    let found = photo(s, account, &mbid).await?;
    let any = found.is_some();
    keep(s, subject.clone(), found).await;
    Ok(any.then_some(subject))
}

async fn photo(
    s: &App,
    account: i64,
    mbid: &Mbid,
) -> std::result::Result<Option<(Credit, Sizes)>, Why> {
    let ask = |capability, query| providers::ask(s, account, capability, query, PATIENCE);
    let details = Query::Artist(mbid.clone());
    let item = match ask(Capability::ArtistDetails, details).await {
        Lookup::Found(Answer::ArtistDetails(details)) => details.wikidata,
        Lookup::Unavailable(why) => return Err(why),
        _ => None,
    };
    let Some(item) = item else {
        return Ok(None);
    };
    let file = match ask(Capability::ArtistImage, Query::WikidataImage(item)).await {
        Lookup::Found(Answer::ImageFile(file)) => file,
        Lookup::Unavailable(why) => return Err(why),
        _ => return Ok(None),
    };
    let image = match ask(Capability::ArtistImage, Query::CommonsFile(file)).await {
        Lookup::Found(Answer::Image(image)) if image.reusable => image,
        Lookup::Unavailable(why) => return Err(why),
        _ => return Ok(None),
    };
    // Without what Commons adds to count its visits.
    let url = image.thumbnail.split('?').next().unwrap_or_default();
    let sizes = fetch(s, url, commons, &[providers::agent()]).await?;
    Ok(sizes.map(|sizes| (credit(image), sizes)))
}

fn credit(image: LicensedImage) -> Credit {
    Credit {
        name: None,
        author: image.author,
        license: image.license,
        license_url: image.license_url,
        page: image.page,
    }
}

/// Where Commons keeps its files and their smaller copies: `upload` and `thumb.wikimedia.org`.
fn commons(url: &str) -> bool {
    on_host(url, &[".wikimedia.org"])
}

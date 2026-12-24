//! Who performs what a person heard on YouTube Music, and the photos of those artists (#51, #80).
//!
//! - **Who.** YouTube Music is asked once about each video: its list says where one artist ends and
//!   which page is theirs, and a text does neither («Tyler, The Creator»).
//! - **The photo** is the one of that very page. Whoever comes without a page has no photo: a name
//!   is not looked for.
//! - **When.** Behind, when somebody opens their statistics, a few videos each time. What is kept
//!   serves the next one, whoever heard it: it says nothing of people.
use super::*;
use serde::Serialize;

/// Videos asked about in one visit.
const EACH_TIME: usize = 45;

/// An artist as YouTube Music credits them.
pub(crate) struct Face {
    pub(crate) name: String,
    pub(crate) channel: String,
}

/// The page of an artist, known to be theirs, and the photo it has.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    channel_id: String,
    cover_art: String,
}

/// A video to know who performs it.
pub(super) struct Heard {
    pub(super) account: i64,
    pub(super) evidence: Evidence,
    video: String,
}

fn digest(kind: &str, parts: [&str; 2]) -> Evidence {
    let mut hash = Sha256::new();
    for part in [kind, parts[0], parts[1]] {
        hash.update(part);
        hash.update([0]);
    }
    let mut out = [0; 16];
    out.copy_from_slice(&hash.finalize()[..16]);
    out
}

/// The pages with a photo known for some artists, by name, asking behind for the rest and for who
/// performs the first of the `unknown` videos. Also whether something is being looked for: soon
/// there will be more to tell.
pub(crate) async fn complete(
    s: &App,
    account: i64,
    unknown: Vec<String>,
    artists: Vec<Face>,
) -> (HashMap<String, Page>, bool) {
    let mut pages = HashMap::new();
    let artists: Vec<(Evidence, Face)> = artists
        .into_iter()
        .filter(|a| youtube::channel(&a.channel) && !youtube::nobody(&a.name))
        .map(|a| (digest("page", [&a.channel, &a.name]), a))
        .collect();
    let videos: Vec<(Evidence, String)> = unknown
        .into_iter()
        .map(|video| (digest("video", [&video, ""]), video))
        .collect();
    let nothing = artists.is_empty() && videos.is_empty();
    if nothing || !Sources::of(s).youtube || !providers::allowed(s, account).await {
        return (pages, false);
    }
    let all: Vec<Evidence> = artists.iter().map(|(e, _)| *e).collect();
    let all: Vec<Evidence> = all
        .into_iter()
        .chain(videos.iter().map(|(e, _)| *e))
        .collect();
    let Some(mut faces) = faces(s, all.clone()).await else {
        return (pages, false);
    };
    // Of a video only this is kept here: that not long ago it credited nobody.
    let of_videos = faces.split_off(artists.len());
    let mut wanted = Vec::new();
    for ((evidence, artist), face) in artists.into_iter().zip(faces) {
        if let Some(photo) = face.photo {
            let page = Page {
                channel_id: artist.channel.clone(),
                cover_art: photo.cover,
            };
            pages.insert(artist.name.clone(), page);
        }
        if face.due && !s.library.photos.pending(&evidence) {
            let one = Wanted {
                account,
                evidence,
                who: home::Heard::new(artist.name, Vec::new(), Vec::new()),
                titles: Vec::new(),
                videos: Vec::new(),
                channel: Some(artist.channel),
                open: true,
                failed: 0,
            };
            wanted.push((one, false));
        }
    }
    // Each one goes before the last.
    wanted.reverse();
    want(s, wanted, false);
    let due = videos.into_iter().zip(of_videos);
    let due = due
        .filter(|(_, face)| face.due)
        .map(|((evidence, video), _)| Heard {
            account,
            evidence,
            video,
        });
    let mut waiting = s.library.photos.lock();
    if !resting(waiting.first_rests) {
        // The ones that said nothing leave their place to the next.
        let due: Vec<Heard> = due
            .filter(|one| !waiting.unanswered.contains_key(&one.evidence))
            .take(EACH_TIME)
            .collect();
        for one in due {
            if !waiting.has(&one.evidence) && waiting.heard.len() < HEARD {
                waiting.heard.push_back(one);
            }
        }
        start(s, &mut waiting);
    }
    let pending = all.iter().any(|evidence| waiting.has(evidence));
    (pages, pending)
}

/// Asks who performs some videos and keeps it. Whether YouTube Music is not answering at all.
pub(super) async fn ask(s: &App, batch: Vec<Heard>) -> bool {
    let ask = youtube::Asking::new(s, batch[0].account);
    let videos = batch.iter().map(|one| one.video.clone()).collect();
    let answers: youtube::Answers<Vec<youtube::Credited>> =
        ask.helper("credits", "videoIds", videos, false).await;
    for one in batch {
        match answers.get(&one.video).cloned().flatten() {
            Some(credits) if credits.is_empty() => {
                remember(s, one.evidence, None, NOT_FOUND_MS).await;
            }
            Some(credits) => youtube::keep_credits(s, &one.video, &credits).await,
            None => unanswered(s, one.evidence),
        }
    }
    ask.down()
}

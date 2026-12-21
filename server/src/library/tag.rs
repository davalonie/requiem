//! Tags of a downloaded song (#85), as 0.X wrote them with mutagen (services/tagger_service.py):
//! title, artist, album and album artist; the performers one by one when the source listed more
//! than one; position, disc and original date when the source states them; the cover.
use lofty::{
    config::WriteOptions,
    picture::{MimeType, Picture, PictureType},
    prelude::*,
    tag::{Tag, TagItem},
};
use std::path::Path;

pub(crate) const DEFAULT_ALBUM: &str = "Singles";

#[derive(Debug, Default, Clone)]
pub(crate) struct Tags {
    /// The text shown for the song, with every collaborator.
    pub artist: String,
    pub title: String,
    pub album: String,
    /// What the source states; otherwise see [`album_artist`].
    pub album_artist: Option<String>,
    /// The structured list of performers, when the source gives one.
    pub artists: Vec<String>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub date: Option<String>,
    /// A JPEG.
    pub cover: Option<Vec<u8>>,
}

/// The names of a structured artist list, in order, without blanks or repeats.
pub(crate) fn clean_artists<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim();
        if !name.is_empty() && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    }
    out
}

/// Who an album belongs to, which is what makes its songs group as one album in Navidrome: the
/// album artist the source states, else the first name of the structured list, else the artist
/// text as written. Free text is never split: «Tyler, The Creator» is one name.
pub(crate) fn album_artist(artist: &str, artists: &[String], stated: Option<&str>) -> String {
    match stated.map(str::trim) {
        Some(s) if !s.is_empty() => s.to_owned(),
        _ => artists
            .first()
            .cloned()
            .unwrap_or_else(|| artist.to_owned()),
    }
}

/// A date written YYYY, YYYY-MM or YYYY-MM-DD from year 1000 on; never a guess.
pub(crate) fn plain_date(text: &str) -> Option<String> {
    let t = text.trim();
    let b = t.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    let number = |r: std::ops::Range<usize>| t[r].parse::<u32>().ok();
    let ok = match b.len() {
        4 => digits(0..4),
        7 => digits(0..4) && b[4] == b'-' && digits(5..7) && (1..=12).contains(&number(5..7)?),
        10 => {
            digits(0..4)
                && b[4] == b'-'
                && digits(5..7)
                && (1..=12).contains(&number(5..7)?)
                && b[7] == b'-'
                && digits(8..10)
                && (1..=31).contains(&number(8..10)?)
        }
        _ => false,
    };
    (ok && b[0] != b'0').then(|| t.to_owned())
}

/// Write the tags into `file`, keeping its audio as it is.
pub(crate) fn write(file: &Path, tags: &Tags) -> std::io::Result<()> {
    let tagged = lofty::read_from_path(file).map_err(|e| std::io::Error::other(e.to_string()))?;
    let mut tag = Tag::new(tagged.primary_tag_type());
    tag.insert_text(ItemKey::TrackArtist, tags.artist.clone());
    tag.insert_text(ItemKey::TrackTitle, tags.title.clone());
    let album = if tags.album.trim().is_empty() {
        DEFAULT_ALBUM
    } else {
        tags.album.trim()
    };
    tag.insert_text(ItemKey::AlbumTitle, album.to_owned());
    tag.insert_text(
        ItemKey::AlbumArtist,
        album_artist(&tags.artist, &tags.artists, tags.album_artist.as_deref()),
    );
    if tags.artists.len() > 1 {
        for name in &tags.artists {
            tag.push(TagItem::new(
                ItemKey::TrackArtists,
                lofty::tag::ItemValue::Text(name.clone()),
            ));
        }
    }
    if let Some(n) = tags.track.filter(|n| (1..=999).contains(n)) {
        tag.set_track(n);
    }
    if let Some(n) = tags.disc.filter(|n| (1..=99).contains(n)) {
        tag.set_disk(n);
    }
    // ORIGINALDATE on purpose: Navidrome tells editions apart by DATE/RELEASEDATE, so writing those
    // splits an album between songs with different dates (0.X, checked on Navidrome 0.64.2).
    if let Some(date) = tags.date.as_deref().and_then(plain_date) {
        tag.insert_text(ItemKey::OriginalReleaseDate, date);
    }
    if let Some(jpeg) = &tags.cover {
        tag.push_picture(
            Picture::unchecked(jpeg.clone())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Jpeg)
                .build(),
        );
    }
    tag.save_to_path(file, WriteOptions::default())
        .map_err(|e| std::io::Error::other(e.to_string()))
}

/// A thumbnail as a JPEG of at most 1200 px a side, from whatever image the provider gave.
pub(crate) fn cover_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory(bytes).ok()?;
    let image = if image.width() > 1200 || image.height() > 1200 {
        image.thumbnail(1200, 1200)
    } else {
        image
    };
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .to_rgb8()
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn the_album_belongs_to_the_stated_artist_then_the_first_performer() {
        let list = clean_artists([" Ola Lenta", "Faro Sur", "Ola Lenta", ""]);
        assert_eq!(list, ["Ola Lenta", "Faro Sur"]);
        assert_eq!(
            album_artist("Ola Lenta, Faro Sur", &list, Some(" Varios ")),
            "Varios"
        );
        assert_eq!(
            album_artist("Ola Lenta, Faro Sur", &list, None),
            "Ola Lenta"
        );
        assert_eq!(
            album_artist("Tyler, The Creator", &[], Some("")),
            "Tyler, The Creator"
        );
    }

    #[test]
    fn only_plain_dates_are_written() {
        for good in ["1999", "1999-02", "1999-02-28", " 2024-12-01 "] {
            assert!(plain_date(good).is_some(), "{good}");
        }
        for bad in [
            "0999",
            "1999-13",
            "1999-02-32",
            "99",
            "1999/02/01",
            "1999-2-1",
            "",
        ] {
            assert!(plain_date(bad).is_none(), "{bad}");
        }
    }

    /// A real download (`REQUIEM_TAG_SAMPLE`: a folder with the helper's `audio.*` and its
    /// thumbnail) tagged on a copy and read back: the provider's WebP becomes the JPEG cover.
    #[test]
    #[ignore = "needs a real download"]
    fn tags_a_real_download() {
        use lofty::prelude::*;
        let dir = std::path::PathBuf::from(std::env::var("REQUIEM_TAG_SAMPLE").unwrap());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        let audio = names
            .iter()
            .find(|p| p.extension().is_some_and(|e| e == "m4a" || e == "opus"))
            .unwrap();
        let thumb = names
            .iter()
            .find(|p| p.extension().is_some_and(|e| e == "webp" || e == "jpg"))
            .unwrap();
        let work = tempfile::tempdir().unwrap();
        let copy = work.path().join(audio.file_name().unwrap());
        std::fs::copy(audio, &copy).unwrap();
        let before = std::fs::metadata(&copy).unwrap().len();
        let tags = Tags {
            artist: "Artista".into(),
            title: "Título".into(),
            album: "Álbum".into(),
            artists: vec!["Artista".into(), "Invitada".into()],
            date: Some("1997-10-01".into()),
            cover: cover_jpeg(&std::fs::read(thumb).unwrap()),
            ..Tags::default()
        };
        assert!(tags.cover.is_some());
        write(&copy, &tags).unwrap();
        let tagged = lofty::read_from_path(&copy).unwrap();
        let tag = tagged.primary_tag().unwrap();
        assert_eq!(tag.title().as_deref(), Some("Título"));
        assert_eq!(
            tag.get_string(ItemKey::OriginalReleaseDate),
            Some("1997-10-01")
        );
        assert_eq!(tag.get_strings(ItemKey::TrackArtists).count(), 2);
        assert_eq!(tag.pictures()[0].mime_type(), Some(&MimeType::Jpeg));
        if let Ok(out) = std::env::var("REQUIEM_TAG_OUT") {
            std::fs::copy(&copy, out).unwrap();
        }
        let duration = tagged.properties().duration().as_secs();
        eprintln!(
            "bytes {before} -> {}, duration {duration} s",
            std::fs::metadata(&copy).unwrap().len()
        );
        assert!(duration > 0);
    }
}

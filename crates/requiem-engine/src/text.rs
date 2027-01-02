//! Text keys shared with 0.X's matcher (`homelab/matcher.py`): normalised text, version markers
//! and credits. They decide when two reports name the same recording and the same artist.

use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

/// NFKD, case-folded, without combining marks; anything but letters, digits, `_` and spaces
/// becomes a space, and runs of spaces collapse (0.X `normalized`).
pub fn normalized(text: &str) -> String {
    let folded: String = text
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
        .replace('ß', "ss");
    let spaced: String = folded
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What makes a recording another version of the same song. Two recordings with different
/// markers are never the same: a live take is not the studio one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Version {
    Live,
    Remix,
    Cover,
    Instrumental,
    Acoustic,
    Remaster,
    Rerecord,
}

static MARKERS: LazyLock<Vec<(Version, Regex)>> = LazyLock::new(|| {
    [
        (Version::Live, r"\b(live|en directo|en vivo|concert)\b"),
        (Version::Remix, r"\b(remix|mix|edit)\b"),
        (Version::Cover, r"\b(cover|tribute)\b"),
        (Version::Instrumental, r"\b(instrumental|karaoke)\b"),
        (Version::Acoustic, r"\b(acoustic|acustic[ao]|unplugged)\b"),
        (Version::Remaster, r"\b(remaster(?:ed)?|remasterizad[ao])\b"),
        (
            Version::Rerecord,
            r"\b(re[ -]?recorded|taylor.s version|nueva version)\b",
        ),
    ]
    .into_iter()
    .map(|(v, p)| (v, Regex::new(p).expect("marker pattern")))
    .collect()
});

pub fn version(text: &str) -> BTreeSet<Version> {
    let text = normalized(text);
    MARKERS
        .iter()
        .filter(|(_, pattern)| pattern.is_match(&text))
        .map(|(v, _)| *v)
        .collect()
}

static FEAT_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[\[(]\s*(?:feat\.?|ft\.?|featuring)\s+([^()\[\]]+)[\])]").unwrap()
});
static FEAT_TAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+(.+)$").unwrap());
static FEAT_SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\s+").unwrap());

/// The base title without explicit `feat.` credits, and every credited artist (0.X `credits`
/// with no corroborating list): the main field splits on commas, guests on commas and
/// semicolons. «&», «y» and «and» stay inside a name: they are part of band names.
pub fn credits(title: &str, artist: &str) -> (String, BTreeSet<String>) {
    credits_known(title, artist, &BTreeSet::new())
}

static GUEST_JOIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*&\s*|\s+(?:and|y)\s+").unwrap());

/// A guest credit split on «&», «and» or «y» only when `known` (another source's explicit
/// list) names every part; a complete known name is kept whole (0.X `_featured_credits`).
fn featured_credits(value: &str, known: &BTreeSet<String>) -> BTreeSet<String> {
    let whole = normalized(value);
    if known.contains(&whole) {
        return [whole].into();
    }
    let mut artists = BTreeSet::new();
    for part in value.split([',', ';']) {
        let name = normalized(part);
        if name.is_empty() {
            continue;
        }
        let separated: BTreeSet<String> = GUEST_JOIN.split(part).map(normalized).collect();
        if !known.contains(&name) && separated.len() > 1 && separated.is_subset(known) {
            artists.extend(separated);
        } else {
            artists.insert(name);
        }
    }
    artists
}

/// [`credits`], corroborated by `known`: 0.X `credits(obj, known_artists)`.
pub fn credits_known(
    title: &str,
    artist: &str,
    known: &BTreeSet<String>,
) -> (String, BTreeSet<String>) {
    let mut guests: Vec<String> = Vec::new();
    let title = FEAT_GROUP.replace_all(title, |c: &regex::Captures| {
        guests.push(c[1].to_owned());
        ""
    });
    let title = FEAT_TAIL
        .replace(&title, |c: &regex::Captures| {
            guests.push(c[1].to_owned());
            ""
        })
        .into_owned();
    let mut parts = FEAT_SPLIT.split(artist);
    let main = parts.next().unwrap_or("");
    guests.extend(parts.map(str::to_owned));
    let mut artists: BTreeSet<String> = main
        .split(',')
        .map(normalized)
        .filter(|a| !a.is_empty())
        .collect();
    for guest in &guests {
        artists.extend(featured_credits(guest, known));
    }
    (normalized(&title), artists)
}

static JOINT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s*[,&]\s*|\s+(?:and|y|x)\s+").unwrap());

/// The people of a joint name («A & B», «A, B y C», «A x B») as `credited` writes them, in the
/// order of the name. Only when it lists every one of them: a duo's name reads the same as two
/// people, and only a credit that names them apart tells. The longest credited name wins, so
/// «Natos y Waor & Nube» is a duo and a guest when those are the two credited.
pub fn people(joint: &str, credited: &[String]) -> Option<Vec<String>> {
    let joint = joint.trim();
    let cuts: Vec<(usize, usize)> = JOINT
        .find_iter(joint)
        .map(|m| (m.start(), m.end()))
        .collect();
    let starts: Vec<usize> = [0].into_iter().chain(cuts.iter().map(|c| c.1)).collect();
    let ends: Vec<usize> = (cuts.iter().map(|c| c.0)).chain([joint.len()]).collect();
    let credited: Vec<(String, &String)> = credited.iter().map(|n| (normalized(n), n)).collect();
    // From each part on, who it is and where the next one starts.
    let mut from: Vec<Option<(&String, usize)>> = vec![None; starts.len() + 1];
    for start in (0..starts.len()).rev() {
        from[start] = (start..ends.len()).rev().find_map(|end| {
            let name = normalized(&joint[starts[start]..ends[end]]);
            let (_, known) = credited.iter().find(|(n, _)| !n.is_empty() && *n == name)?;
            (end + 1 == ends.len() || from[end + 1].is_some()).then_some((*known, end + 1))
        });
    }
    let (mut out, mut at) = (Vec::new(), 0);
    while at < starts.len() {
        let (name, next) = from[at]?;
        out.push(name.clone());
        at = next;
    }
    Some(out)
}

static FEAT_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s+([\[(]?)(?:feat\.?|ft\.?|featuring)\s+").unwrap());

/// A name without its «feat.», «ft.» or «featuring», and whoever comes after: nobody has those in
/// their name.
pub fn featuring(name: &str) -> Vec<&str> {
    let name = name.trim();
    let parts: Vec<&str> = FEAT_NAME
        .split(name)
        .map(|part| part.trim().trim_end_matches([')', ']']).trim_end())
        .collect();
    // «Little Feat & Friends» has nobody after it.
    let people = |part: &&str| part.starts_with(|c: char| c.is_alphanumeric());
    if parts.len() > 1 && parts.iter().skip(1).all(people) && !parts[0].is_empty() {
        parts
    } else {
        vec![name]
    }
}

/// The first listed artist (0.X `primary`): the only credit some providers give.
pub fn primary(artist: &str) -> String {
    let joined = FEAT_SPLIT.replace_all(artist, ",");
    normalized(joined.split(',').next().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_joint_name_is_told_apart_only_by_who_is_credited() {
        let people = |joint: &str, credited: &[&str]| {
            let credited: Vec<String> = credited.iter().map(|n| n.to_string()).collect();
            people(joint, &credited).map(|names| names.join(" | "))
        };
        let found = |names: &str| Some(names.to_owned());
        let three = ["Mar Azul", "El Viento", "Faro"];
        assert_eq!(
            people("MAR AZUL & El Viento", &three),
            found("Mar Azul | El Viento")
        );
        assert_eq!(
            people("El Viento x Mar Azul", &three),
            found("El Viento | Mar Azul")
        );
        assert_eq!(
            people("Mar Azul, El Viento y Faro", &three),
            found("Mar Azul | El Viento | Faro")
        );
        assert_eq!(
            people("Mar Azul & Otra", &three),
            None,
            "one of them is not credited"
        );
        // A duo next to somebody else is one of the two.
        let duo = ["Sol y Sal", "Faro"];
        assert_eq!(people("Sol y Sal & Faro", &duo), found("Sol y Sal | Faro"));
        assert_eq!(people("Sol y Sal", &duo), found("Sol y Sal"));
        assert_eq!(people("Sol y Sal", &["Sol", "Faro"]), None);
        assert_eq!(people("", &three), None);
        assert_eq!(people("& & &", &three), None);
        // Letters inside a word join nobody.
        assert_eq!(people("Maxy Yoyo", &["Ma", "Yoyo"]), None);
    }

    #[test]
    fn whoever_comes_after_feat_is_somebody_else() {
        for name in [
            "Faro feat Nube",
            "Faro ft. Nube",
            "Faro Featuring Nube",
            "Faro (feat. Nube)",
        ] {
            assert_eq!(featuring(name), ["Faro", "Nube"], "{name}");
        }
        for name in [
            "Faro",
            "Little Feat",
            "Little Feat & Friends",
            "Feat Nube",
            "Lofty Nube",
            "",
        ] {
            assert_eq!(featuring(name), [name], "{name}");
        }
        assert_eq!(
            featuring("Faro feat. Nube & Mar ft. Sal"),
            ["Faro", "Nube & Mar", "Sal"]
        );
    }

    #[test]
    fn keys_follow_0x() {
        // Values printed by 0.X's matcher for the same inputs.
        assert_eq!(
            normalized("  Canción—Única (Remix)  "),
            "cancion unica remix"
        );
        assert_eq!(normalized("Straße"), "strasse");
        assert_eq!(normalized("Ｆｕｌｌ ｗｉｄｔｈ"), "full width");
        assert_eq!(normalized("Kase.O"), "kase o");
        assert_eq!(
            version("Song (Live at Wembley) - 2011 Remaster"),
            [Version::Live, Version::Remaster].into()
        );
        assert_eq!(version("Mixtape"), BTreeSet::new(), "a whole word only");
        assert_eq!(
            version("Love Story (Taylor's Version)"),
            [Version::Rerecord].into()
        );
        assert_eq!(version("Acústica"), [Version::Acoustic].into());
        let (title, artists) = credits("Luz (feat. Ana & Bea)", "Ola Lenta, Faro Sur ft. Cielo");
        assert_eq!(title, "luz");
        assert_eq!(
            artists,
            ["ana bea", "cielo", "faro sur", "ola lenta"]
                .map(String::from)
                .into()
        );
        let (title, artists) = credits("Brisa feat. Mar", "Natos y Waor");
        assert_eq!((title.as_str(), artists.len()), ("brisa", 2));
        assert!(artists.contains("natos y waor"), "«y» joins a band name");
        assert_eq!(primary("Ola Lenta feat. Mar, Cielo"), "ola lenta");
    }
}

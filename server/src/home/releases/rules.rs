//! The calendar's rules, without network or storage: when two titles are the same release, who a
//! credit names, which store profile is an artist, what a release's evidence says about it and
//! which releases Inicio shows. Ported from the study of 21-12-2026 (`tools/lab/calendar_study.py`)
//! and from 0.X `homelab/releases.py`, with their tests.
use jiff::civil::Date;
use regex::Regex;
use requiem_engine::text::normalized;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

/// Days shown before and after today.
pub(super) const WINDOW: i64 = 28;
/// Releases on the shelf.
const SHELF: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Album,
    Ep,
    Single,
}
impl Kind {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text.to_lowercase().as_str() {
            "album" => Some(Self::Album),
            "ep" => Some(Self::Ep),
            "single" => Some(Self::Single),
            _ => None,
        }
    }
    pub(super) fn stored(self) -> &'static str {
        match self {
            Self::Album => "album",
            Self::Ep => "ep",
            Self::Single => "single",
        }
    }
    /// As the clients know it.
    pub(super) fn shown(self) -> &'static str {
        match self {
            Self::Album => "Album",
            Self::Ep => "EP",
            Self::Single => "Single",
        }
    }
    /// A title track and its album share a title, not a release.
    fn same_format(self, other: Self) -> bool {
        (self == Self::Single) == (other == Self::Single)
    }
}

// Titles ---------------------------------------------------------------------------------------

static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[]([^)\]]*)[)\]]").unwrap());
static DASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s[-–—]\s").unwrap());
static CREDIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(feat|ft|featuring|with|con|prod|produced by)\b").unwrap());
static FEAT_TAIL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\s(?:feat\.?|ft\.?|featuring)\s.*$").unwrap());
/// The same record sold again: its mark is not part of the title.
static EDITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(remaster(ed)?|remasterizad[ao]|deluxe|anniversary|aniversario|expanded|edition|edicion|reissue|reedicion|explicit|bonus)\b",
    )
    .unwrap()
});

/// What two sources must share to name the same release: the title without credits, edition marks,
/// case, accents or punctuation. Any other part stays («Live», «Remix», «Parte 2»): it names
/// another release.
pub(super) fn release_key(title: &str) -> String {
    let squeeze = |t: &str| normalized(t).replace([' ', '_'], "");
    let mut kept = String::new();
    let rest = BRACKETS.replace_all(title, " ");
    let rest = FEAT_TAIL.replace(&rest, "");
    let mut pieces = DASH.split(&rest);
    let main = squeeze(pieces.next().unwrap_or(""));
    let extras = BRACKETS
        .captures_iter(title)
        .map(|c| c[1].to_owned())
        .chain(pieces.map(str::to_owned));
    for extra in extras {
        let text = normalized(&extra);
        if text.is_empty() || CREDIT.is_match(&text) || EDITION.is_match(&text) {
            continue;
        }
        kept.push('+');
        kept.push_str(&squeeze(&extra));
    }
    if main.is_empty() && kept.is_empty() {
        return squeeze(title);
    }
    main + &kept
}

/// A song's title without the guests it names: sources list them in different orders.
pub(super) fn without_guests(title: &str) -> String {
    let rest = BRACKETS.replace_all(title, |c: &regex::Captures| {
        if CREDIT.is_match(&normalized(&c[1])) {
            String::new()
        } else {
            c[0].to_owned()
        }
    });
    let rest = FEAT_TAIL.replace(&rest, "");
    let rest = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    if rest.is_empty() {
        title.to_owned()
    } else {
        rest
    }
}

// Credits --------------------------------------------------------------------------------------

static JOIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*[,;/+&]\s*|\s+(?:y|e|and|x|con|with|vs\.?|feat\.?|ft\.?|featuring)\s+")
        .unwrap()
});
static GUESTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[\s(\[](?:feat\.?|ft\.?|featuring)\s+").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Main,
    Featured,
}

/// Whether `credit` names `artist` whole: «Natos y Waor, Recycled J & Nach» names «Natos y Waor»
/// and «Nach», and «Nach Scratch» does not name «Nach». The position is the credited piece's.
fn names(credit: &str, artist: &str) -> Option<usize> {
    let key = normalized(artist);
    if key.is_empty() {
        return None;
    }
    let mut spans = Vec::new();
    let mut at = 0;
    for m in JOIN.find_iter(credit) {
        spans.push((at, m.start()));
        at = m.end();
    }
    spans.push((at, credit.len()));
    // A name may hold a separator itself, so runs of pieces are tried too.
    (0..spans.len()).find(|&i| {
        spans[i..]
            .iter()
            .take(6)
            .any(|end| normalized(&credit[spans[i].0..end.1]) == key)
    })
}

/// The artist's part in a release, from its credit and the guests named in its title.
pub(super) fn role(credit: &str, title: &str, artist: &str) -> Option<(Role, usize)> {
    let (main, guests) = match GUESTS.find(credit) {
        Some(m) => (&credit[..m.start()], &credit[m.end()..]),
        None => (credit, ""),
    };
    if let Some(position) = names(main, artist) {
        return Some((Role::Main, position));
    }
    let close = |c: char| matches!(c, ')' | ']');
    if let Some(position) = names(guests.trim_end_matches(close), artist) {
        return Some((Role::Featured, 100 + position));
    }
    let titled = GUESTS.find(title).map(|m| &title[m.end()..])?;
    let titled = titled.split(close).next().unwrap_or("");
    names(titled, artist).map(|position| (Role::Featured, 200 + position))
}

fn alone(credit: &str, artist: &str) -> bool {
    let squeeze = |t: &str| normalized(t).replace(' ', "");
    squeeze(credit) == squeeze(artist)
}

/// Every name a credit may mean, to compare two credits: its pieces and the whole.
fn credited(credit: &str) -> BTreeSet<String> {
    JOIN.split(credit)
        .chain([credit])
        .map(normalized)
        .filter(|n| !n.is_empty())
        .collect()
}

// Dates ----------------------------------------------------------------------------------------

pub(super) fn day(text: &str) -> Option<Date> {
    (text.len() == 10).then(|| text.parse().ok())?
}

/// The latest day a partial date can mean: «2022» → 31-12-2022, «2022-03» → 31-03-2022.
fn latest_day(text: &str) -> Option<Date> {
    match text.len() {
        4 => Date::new(text.parse().ok()?, 12, 31).ok(),
        7 => Some(format!("{text}-01").parse::<Date>().ok()?.last_of_month()),
        _ => day(text),
    }
}

pub(super) fn days_between(from: Date, to: Date) -> i64 {
    from.until(to).map_or(i64::MAX, |s| i64::from(s.get_days()))
}

pub(super) fn in_window(day: Date, today: Date, margin: i64) -> bool {
    days_between(today, day).abs() <= WINDOW + margin
}

// Store profiles -------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Link {
    /// The only profile with evidence among several.
    Confirmed,
    /// The only profile with the name, and it has evidence.
    Single,
    Tied,
    Unconfirmed,
}
impl Link {
    pub(super) fn trusted(self) -> bool {
        matches!(self, Self::Confirmed | Self::Single)
    }
    pub(super) fn stored(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Single => "single",
            Self::Tied => "tied",
            Self::Unconfirmed => "unconfirmed",
        }
    }
}

/// The profile whose catalogue shares most titles with what is known of the artist: its index, the
/// titles shared and the verdict. A name alone never links a profile.
pub(super) fn choose_profile(
    profiles: &[BTreeSet<String>],
    reference: &BTreeSet<String>,
) -> Option<(usize, usize, Link)> {
    let shared: Vec<usize> = profiles
        .iter()
        .map(|p| p.intersection(reference).count())
        .collect();
    let best = *shared.iter().max()?;
    let index = shared.iter().position(|n| *n == best)?;
    let link = if best == 0 {
        Link::Unconfirmed
    } else if profiles.len() == 1 {
        Link::Single
    } else if shared.iter().filter(|n| **n == best).count() > 1 {
        Link::Tied
    } else {
        Link::Confirmed
    };
    Some((index, best, link))
}

/// Whether a profile shares so many titles that no homonym's could share more: the rest need not be
/// read. A quarter of its catalogue keeps a long one from passing with common titles («Intro»).
pub(super) fn decisive(profile: &BTreeSet<String>, reference: &BTreeSet<String>) -> bool {
    let shared = profile.intersection(reference).count();
    shared >= 5 && shared * 4 >= profile.len()
}

// Evidence -------------------------------------------------------------------------------------

/// A release another source dates: MusicBrainz's groups, YouTube Music's list with its year, or an
/// earlier record of the same store profile.
#[derive(Debug, Clone)]
pub(super) struct Known {
    pub(super) key: String,
    pub(super) kind: Option<Kind>,
    pub(super) date: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Confirmed,
    Unconfirmed,
    Reissue,
}
impl Status {
    pub(super) fn stored(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Unconfirmed => "unconfirmed",
            Self::Reissue => "reissue",
        }
    }
}

/// The original date of a record put on sale again: the earliest date a source gives the same title
/// and format more than 28 days before.
pub(super) fn original_date<'a>(
    key: &str,
    kind: Kind,
    date: Date,
    known: impl IntoIterator<Item = &'a Known>,
) -> Option<String> {
    known
        .into_iter()
        .filter(|k| k.key == key && k.kind.is_none_or(|other| other.same_format(kind)))
        .filter_map(|k| Some((latest_day(&k.date)?, &k.date)))
        .filter(|(latest, _)| days_between(*latest, date) > WINDOW)
        .min()
        .map(|(_, date)| date.clone())
}

/// A store release as the rules weigh it.
pub(super) struct Evidence<'a> {
    pub(super) key: &'a str,
    pub(super) credit: &'a str,
    pub(super) holder: Option<&'a str>,
}

/// Three low-confidence signals together: only the store knows the release, it is credited to the
/// artist alone, and its ℗ holder is in none of the artist's corroborated releases. The store files
/// homonyms under one profile (Nach, 21-12-2026). The holder alone never makes a suspect.
pub(super) fn suspect(
    release: &Evidence,
    artist: &str,
    corroborated: &BTreeSet<String>,
    holders: &BTreeSet<String>,
) -> bool {
    !corroborated.contains(release.key)
        && alone(release.credit, artist)
        && !release
            .holder
            .is_some_and(|h| holders.contains(&normalized(h)))
}

// The shelf ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Song {
    pub(super) title: String,
    pub(super) artist: String,
    /// Seconds.
    pub(super) duration: Option<f64>,
}

/// One release an account may see.
#[derive(Debug, Clone)]
pub(super) struct Row {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) credit: String,
    pub(super) kind: Kind,
    pub(super) date: Date,
    pub(super) tracks: Vec<Song>,
    pub(super) has_cover: bool,
    /// The followed artists it was reached through.
    pub(super) followed: BTreeSet<String>,
    /// 0 for artists the person listens to, 1 for similar ones.
    pub(super) group: u8,
}
impl Row {
    fn credits(&self) -> BTreeSet<String> {
        let mut all = credited(&self.credit);
        all.extend(self.followed.iter().map(|n| normalized(n)));
        all
    }
}

/// The same release filed twice: same title and format, at most a day apart, and one names the
/// other's followed artist. A title and a day alone are ambiguous: two artists' «Volver» stay apart.
fn same_work(a: &Row, b: &Row) -> bool {
    let through = |a: &Row, b: &Row| {
        let credits = b.credits();
        a.followed.iter().any(|n| credits.contains(&normalized(n)))
    };
    release_key(&a.title) == release_key(&b.title)
        && a.kind.same_format(b.kind)
        && days_between(a.date, b.date).abs() <= 1
        && (through(a, b) || through(b, a))
}

/// 0.X `choose`: at most twenty releases within four weeks, the ones of listened artists first,
/// newest first, upcoming ones at the end. A single whose song is on a shown album or EP is left
/// out.
pub(super) fn choose(candidates: Vec<Row>, today: Date) -> Vec<Row> {
    let mut unique: Vec<Row> = Vec::new();
    for row in candidates {
        if !in_window(row.date, today, 0) {
            continue;
        }
        match unique
            .iter_mut()
            .find(|k| k.id == row.id || same_work(k, &row))
        {
            Some(kept) => {
                kept.group = kept.group.min(row.group);
                kept.followed.extend(row.followed);
                kept.has_cover |= row.has_cover && kept.id == row.id;
            }
            None => unique.push(row),
        }
    }
    unique.sort_by_cached_key(|r| {
        (
            r.group,
            r.date > today,
            std::cmp::Reverse(r.date),
            r.title.to_lowercase(),
            r.id.clone(),
        )
    });
    // Only an album that really has a place on the shelf hides its singles, and hiding them may
    // bring another album in: repeated until it settles.
    let mut selected: Vec<usize> = (0..unique.len().min(SHELF)).collect();
    for _ in 0..SHELF {
        let mut on_records: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for row in selected.iter().map(|i| &unique[*i]) {
            if row.kind == Kind::Single {
                continue;
            }
            let credits = row.credits();
            for song in &row.tracks {
                on_records
                    .entry(release_key(&song.title))
                    .or_default()
                    .extend(credits.iter().cloned());
            }
        }
        let next: Vec<usize> = (0..unique.len())
            .filter(|i| {
                let row = &unique[*i];
                row.kind != Kind::Single || {
                    let key = release_key(&row.title);
                    on_records
                        .get(&key)
                        .is_none_or(|credits| credits.is_disjoint(&row.credits()))
                }
            })
            .take(SHELF)
            .collect();
        let settled = next == selected;
        selected = next;
        if settled {
            break;
        }
    }
    let keep: BTreeSet<usize> = selected.into_iter().collect();
    let mut shown: Vec<Row> = unique
        .into_iter()
        .enumerate()
        .filter(|(i, _)| keep.contains(i))
        .map(|(_, r)| r)
        .collect();
    shown.sort_by_key(|r| r.date > today);
    shown
}

#[cfg(test)]
mod unit {
    use super::*;

    fn date(text: &str) -> Date {
        text.parse().unwrap()
    }
    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }
    fn row(id: &str, kind: Kind, artist: &str, title: &str, day: &str, tracks: &[&str]) -> Row {
        Row {
            id: id.into(),
            title: title.into(),
            credit: artist.into(),
            kind,
            date: date(day),
            tracks: tracks
                .iter()
                .map(|t| Song {
                    title: (*t).into(),
                    artist: artist.into(),
                    duration: None,
                })
                .collect(),
            has_cover: false,
            followed: set(&[artist]),
            group: 0,
        }
    }
    fn credited_as(mut row: Row, credit: &str) -> Row {
        row.credit = credit.into();
        row
    }
    fn ids(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn a_title_loses_credits_and_edition_marks_but_not_what_makes_it_another_release() {
        for (a, b) in [
            ("MADRIZ", "Madriz!"),
            ("NADA HA CAMBIADO (feat. Suite Soprano)", "Nada ha cambiado"),
            ("Brisa feat. Mar", "BRISA"),
            ("Nevermind (Remastered)", "Nevermind"),
            ("Costa - Deluxe Edition", "Costa"),
            ("Kase.O", "Kase O"),
        ] {
            assert_eq!(release_key(a), release_key(b), "{a} / {b}");
        }
        for (a, b) in [
            ("Costa (Live)", "Costa"),
            ("Costa (Ana Remix)", "Costa (Bea Remix)"),
            ("Espiral - Parte 1", "Espiral - Parte 2"),
            ("5 Gramos #1", "5 Gramos #2"),
        ] {
            assert_ne!(release_key(a), release_key(b), "{a} / {b}");
        }
        for (title, bare) in [
            (
                "El Mismo Consumismo (feat. Kase.O, Demo D Brusko & Split DJ)",
                "El Mismo Consumismo",
            ),
            ("Costa (Live) feat. Mar", "Costa (Live)"),
            ("Costa (Ana Remix) [feat. Mar]", "Costa (Ana Remix)"),
            ("(feat. Mar)", "(feat. Mar)"),
        ] {
            assert_eq!(without_guests(title), bare);
        }
        assert_eq!(release_key("東京"), "東京");
        assert!(!release_key("(Intro)").is_empty());
        assert!(!release_key("(feat.)").is_empty());
    }

    #[test]
    fn a_credit_names_whole_artists_only() {
        let credit = "Natos y Waor, Recycled J, Morad & Hijos de la Ruina";
        for (name, position) in [
            ("Natos y Waor", 0),
            ("recycled j", 2),
            ("Hijos de la Ruina", 4),
        ] {
            assert_eq!(
                role(credit, "MI VIDA", name),
                Some((Role::Main, position)),
                "{name}"
            );
        }
        assert_eq!(role("Nach Scratch", "Luz", "Nach"), None);
        assert_eq!(role("Varios Artistas", "Raíces", "Recycled J"), None);
        assert_eq!(
            role("SamiiRR", "Shukura (feat. Nach)", "Nach").map(|r| r.0),
            Some(Role::Featured)
        );
        assert_eq!(
            role("Psicohiphópatas feat. Kase.O", "Luz", "Kase.O").map(|r| r.0),
            Some(Role::Featured)
        );
        assert_eq!(role("Kensi", "Luz", ""), None);
    }

    #[test]
    fn the_profile_with_most_shared_titles_is_the_artist() {
        let reference = set(&["a", "b", "c"]);
        let pick = |profiles: &[&[&str]]| {
            let sets: Vec<_> = profiles.iter().map(|p| set(p)).collect();
            choose_profile(&sets, &reference)
        };
        assert_eq!(pick(&[]), None);
        assert_eq!(pick(&[&["x"]]), Some((0, 0, Link::Unconfirmed)));
        assert_eq!(pick(&[&["a"]]), Some((0, 1, Link::Single)));
        assert_eq!(
            pick(&[&["x", "a"], &["a", "b"]]),
            Some((1, 2, Link::Confirmed))
        );
        assert_eq!(pick(&[&["a"], &["b"]]), Some((0, 1, Link::Tied)));
        assert!(!Link::Tied.trusted() && !Link::Unconfirmed.trusted());

        let titles = |from: u32, to: u32| (from..to).map(|n| n.to_string()).collect();
        assert!(decisive(&titles(0, 10), &titles(5, 40)));
        assert!(
            !decisive(&titles(0, 10), &titles(6, 40)),
            "four could be chance"
        );
        assert!(
            !decisive(&titles(0, 200), &titles(180, 300)),
            "so could twenty of 200"
        );
    }

    #[test]
    fn a_redated_old_record_keeps_its_original_date() {
        let known = |title: &str, kind, date: &str| Known {
            key: release_key(title),
            kind,
            date: date.into(),
        };
        let original = |title: &str, kind, day: &str, known: &[Known]| {
            original_date(&release_key(title), kind, date(day), known)
        };
        // Real: «Mar y Tierra», from 2022, dated 28-01-2026 by a new upload.
        let mb = [known("Mar y Tierra", Some(Kind::Album), "2022")];
        assert_eq!(
            original("MAR Y TIERRA", Kind::Album, "2026-01-28", &mb).as_deref(),
            Some("2022")
        );
        // The year alone may still be this year's release.
        let mb = [known("Costa", Some(Kind::Ep), "2026")];
        assert_eq!(original("Costa", Kind::Album, "2026-11-18", &mb), None);
        // A few days apart is the same release; a title track is not its album.
        let mb = [
            known("Costa", Some(Kind::Album), "2026-11-10"),
            known("Brisa", Some(Kind::Album), "2020-01-01"),
        ];
        assert_eq!(original("Costa", Kind::Album, "2026-11-18", &mb), None);
        assert_eq!(original("Brisa", Kind::Single, "2026-11-18", &mb), None);
        // Several earlier ones: the first counts, whatever the source.
        let mb = [
            known("Brisa", None, "2021"),
            known("Brisa", Some(Kind::Single), "2019-05"),
        ];
        assert_eq!(
            original("Brisa", Kind::Single, "2026-11-18", &mb).as_deref(),
            Some("2019-05")
        );
    }

    #[test]
    fn only_three_signals_together_make_a_suspect() {
        let corroborated = set(&["urbanologia"]);
        let holders = set(&["universal music spain"]);
        let check = |key, credit, holder| {
            suspect(
                &Evidence {
                    key,
                    credit,
                    holder,
                },
                "Nach",
                &corroborated,
                &holders,
            )
        };
        // Real: singles of other artists called Nach in the MC's profile.
        assert!(check("sainetsauf", "Nach", Some("Nåch")));
        assert!(check("overstimulation", "nach", None));
        assert!(
            !check("urbanologia", "Nach", Some("Otro sello")),
            "corroborated"
        );
        assert!(
            !check("kensi", "Kensi & Nach", Some("Otro sello")),
            "a collaboration"
        );
        assert!(
            !check("nuevo", "Nach", Some("Universal Music Spain")),
            "a known holder"
        );
    }

    #[test]
    fn window_order_and_limit() {
        let today = date("2026-11-19");
        let at = |id: &str, kind, age: i64, tracks: &[&str]| {
            let day = today.checked_add(jiff::Span::new().days(age)).unwrap();
            row(id, kind, "Faro Sur", id, &day.to_string(), tracks)
        };
        let mut rows = vec![
            at("s0", Kind::Single, -1, &["s0"]),
            Row {
                group: 1,
                ..at("a1", Kind::Album, -5, &["s0"])
            },
            at("e2", Kind::Ep, -28, &["t"]),
            at("s3", Kind::Single, 28, &["u"]),
            at("s4", Kind::Single, 29, &[]),
            at("s5", Kind::Single, -29, &[]),
        ];
        assert_eq!(ids(&choose(rows.clone(), today)), ["e2", "a1", "s3"]);
        rows.extend((0..26).map(|i| at(&format!("x{i:02}"), Kind::Album, -i, &[])));
        assert_eq!(choose(rows, today).len(), 20);
    }

    #[test]
    fn pre_release_singles_join_their_record_and_collaborations_come_once() {
        use Kind::{Album, Ep, Single};
        let today = date("2026-11-21");
        let rows = vec![
            row(
                "a",
                Album,
                "Foyone",
                "EN LA CASA",
                "2026-11-03",
                &["El Cabrero", "KETAMINA"],
            ),
            row(
                "b",
                Single,
                "Foyone",
                "EL CABRERO",
                "2026-11-02",
                &["EL CABRERO"],
            ),
            row(
                "c",
                Single,
                "Foyone",
                "KETAMINA",
                "2026-11-02",
                &["Ketamina!"],
            ),
            row(
                "d",
                Ep,
                "Hard GZ",
                "LACOSTA 2.5",
                "2026-11-18",
                &["TODO ESTÁ BIEN"],
            ),
            row(
                "e",
                Single,
                "Hard GZ",
                "TODO ESTÁ BIEN",
                "2026-11-18",
                &["TODO ESTÁ BIEN"],
            ),
            credited_as(
                row(
                    "f",
                    Single,
                    "Natos y Waor",
                    "MI VIDA",
                    "2026-11-13",
                    &["MI VIDA"],
                ),
                "Natos y Waor, Recycled J",
            ),
            Row {
                group: 1,
                ..credited_as(
                    row(
                        "g",
                        Single,
                        "Recycled J",
                        "MI VIDA",
                        "2026-11-13",
                        &["MI VIDA"],
                    ),
                    "Recycled J & Natos y Waor",
                )
            },
            credited_as(
                row(
                    "h",
                    Single,
                    "Midas Alonso",
                    "EL CABRERO",
                    "2026-11-02",
                    &["EL CABRERO"],
                ),
                "Midas Alonso & Foyone",
            ),
            // Another artist's song with the same title on another day is a different song.
            row(
                "i",
                Single,
                "Otro",
                "El Cabrero",
                "2026-11-09",
                &["El Cabrero"],
            ),
        ];
        let shown = |rows: Vec<Row>| {
            let mut all: Vec<(String, String)> = choose(rows, today)
                .iter()
                .map(|r| (r.title.to_lowercase(), r.date.to_string()))
                .collect();
            all.sort();
            all
        };
        let forward = shown(rows.clone());
        assert_eq!(forward.len(), 4, "{forward:?}");
        let backward = shown(rows.into_iter().rev().collect());
        assert_eq!(forward, backward, "whichever artist answers first");
    }

    #[test]
    fn two_artists_with_the_same_title_and_day_both_stay() {
        let today = date("2026-11-21");
        let one = row(
            "v1",
            Kind::Single,
            "Ana Lirio",
            "Volver",
            "2026-11-14",
            &["Volver"],
        );
        let two = row(
            "v2",
            Kind::Single,
            "Bruno Mar",
            "Volver",
            "2026-11-14",
            &["Volver"],
        );
        assert_eq!(choose(vec![one.clone(), two.clone()], today).len(), 2);
        // Only one side names the other: the same collaboration, a day apart in one source.
        let mut partial = credited_as(one, "Ana Lirio & Bruno Mar");
        partial.date = date("2026-11-13");
        assert_eq!(choose(vec![partial.clone(), two.clone()], today).len(), 1);
        assert_eq!(choose(vec![two, partial], today).len(), 1);
    }
}

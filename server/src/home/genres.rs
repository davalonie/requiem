//! The genres a person can choose and a mix can be about: a few families of MusicBrainz genre
//! names. The first name of a family is the one a provider is asked for.
use requiem_engine::text::normalized;

pub(super) struct Family {
    pub(super) slug: &'static str,
    /// As the server names its mix; the web translates it by its slug.
    pub(super) name: &'static str,
    pub(super) genres: &'static [&'static str],
}

const fn family(slug: &'static str, name: &'static str, genres: &'static [&'static str]) -> Family {
    Family { slug, name, genres }
}

pub(super) const FAMILIES: &[Family] = &[
    family(
        "pop",
        "Pop",
        &[
            "pop",
            "dance-pop",
            "electropop",
            "synth-pop",
            "teen pop",
            "latin pop",
            "art pop",
        ],
    ),
    family(
        "hip-hop",
        "Hip hop",
        &[
            "hip hop",
            "rap",
            "boom bap",
            "conscious hip hop",
            "hardcore hip hop",
            "gangsta rap",
            "pop rap",
            "latin hip hop",
            "alternative hip hop",
            "jazz rap",
        ],
    ),
    family(
        "trap",
        "Trap",
        &[
            "trap",
            "latin trap",
            "trap latino",
            "drill",
            "cloud rap",
            "emo rap",
        ],
    ),
    family(
        "reggaeton",
        "Reguetón",
        &[
            "reggaeton",
            "urbano latino",
            "dembow",
            "neoperreo",
            "latin urban",
        ],
    ),
    family(
        "latin",
        "Latina",
        &[
            "latin", "salsa", "bachata", "merengue", "cumbia", "bolero", "ranchera", "corrido",
        ],
    ),
    family(
        "flamenco",
        "Flamenco",
        &[
            "flamenco",
            "flamenco pop",
            "nuevo flamenco",
            "rumba flamenca",
            "rumba",
            "copla",
        ],
    ),
    family(
        "rock",
        "Rock",
        &[
            "rock",
            "alternative rock",
            "hard rock",
            "classic rock",
            "pop rock",
            "latin rock",
            "grunge",
            "progressive rock",
            "psychedelic rock",
        ],
    ),
    family(
        "indie",
        "Indie",
        &[
            "indie rock",
            "indie pop",
            "indie",
            "indie folk",
            "shoegaze",
            "dream pop",
        ],
    ),
    family(
        "electronic",
        "Electrónica",
        &[
            "electronic",
            "house",
            "techno",
            "edm",
            "trance",
            "drum and bass",
            "dance",
            "electro",
            "dubstep",
            "deep house",
            "ambient",
        ],
    ),
    family(
        "rnb-soul",
        "R&B y soul",
        &[
            "r&b",
            "contemporary r&b",
            "soul",
            "neo soul",
            "funk",
            "alternative r&b",
        ],
    ),
    family(
        "metal",
        "Metal",
        &[
            "heavy metal",
            "metal",
            "thrash metal",
            "death metal",
            "black metal",
            "power metal",
            "folk metal",
            "nu metal",
            "metalcore",
        ],
    ),
    family(
        "punk",
        "Punk",
        &[
            "punk rock",
            "punk",
            "hardcore punk",
            "pop punk",
            "ska punk",
            "post-punk",
        ],
    ),
    family(
        "folk",
        "Folk y cantautores",
        &[
            "folk",
            "singer-songwriter",
            "folk rock",
            "americana",
            "contemporary folk",
            "acoustic",
        ],
    ),
    family(
        "jazz",
        "Jazz",
        &[
            "jazz",
            "bebop",
            "cool jazz",
            "swing",
            "vocal jazz",
            "jazz fusion",
        ],
    ),
    family(
        "blues",
        "Blues",
        &["blues", "blues rock", "electric blues", "delta blues"],
    ),
    family(
        "reggae",
        "Reggae",
        &["reggae", "roots reggae", "ska", "dub", "dancehall"],
    ),
    family(
        "country",
        "Country",
        &["country", "country rock", "country pop", "bluegrass"],
    ),
    family(
        "classical",
        "Clásica",
        &[
            "classical",
            "opera",
            "baroque",
            "romantic classical",
            "modern classical",
        ],
    ),
];

pub(super) fn find(slug: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.slug == slug)
}

/// The families some MusicBrainz genres belong to, most fitting first: by how many of the genres
/// each one holds.
pub(super) fn of(genres: &[String]) -> Vec<&'static Family> {
    let names: Vec<String> = genres.iter().map(|g| normalized(g)).collect();
    let mut found: Vec<(usize, &Family)> = FAMILIES
        .iter()
        .map(|f| {
            let shared = f
                .genres
                .iter()
                .filter(|g| names.contains(&normalized(g)))
                .count();
            (shared, f)
        })
        .filter(|(shared, _)| *shared > 0)
        .collect();
    found.sort_by_key(|(shared, _)| std::cmp::Reverse(*shared));
    found.into_iter().map(|(_, f)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use requiem_providers::Genre;
    use std::collections::BTreeSet;

    #[test]
    fn every_genre_can_be_asked_for_and_belongs_to_one_family() {
        let mut seen = BTreeSet::new();
        for f in FAMILIES {
            assert!(seen.insert(f.slug.to_owned()), "{}", f.slug);
            assert!(f.slug.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            for g in f.genres {
                assert!(Genre::parse(g).is_some(), "{g}");
                assert!(seen.insert(format!("genre {}", normalized(g))), "{g}");
            }
        }
    }

    #[test]
    fn an_artist_belongs_to_the_family_with_most_of_its_genres() {
        let slugs = |genres: &[&str]| -> Vec<&str> {
            let genres: Vec<String> = genres.iter().map(|g| (*g).to_owned()).collect();
            of(&genres).iter().map(|f| f.slug).collect()
        };
        assert_eq!(
            slugs(&["Trap", "latin trap", "reggaeton"]),
            ["trap", "reggaeton"]
        );
        assert_eq!(slugs(&["Contemporary R&B"]), ["rnb-soul"]);
        assert!(slugs(&["spoken word"]).is_empty());
    }
}

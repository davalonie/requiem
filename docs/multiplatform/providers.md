# External music providers

[Plan index](README.md) · Contract and study [#86](https://github.com/davalonie/requiem/issues/86) · Engine [#54](https://github.com/davalonie/requiem/issues/54) · Calendar [#89](https://github.com/davalonie/requiem/issues/89) · Photos [#51](https://github.com/davalonie/requiem/issues/51)

The recommendation engine of #54 needs facts that the local library lacks: who an artist is, which
artists are near, which recordings to propose, covers, photos and new releases. This page fixes the
contract every provider follows and records what the free providers deliver. The engine that
uses them is in [Recommendations](recommendations.md).

## Contract

The code is in `crates/requiem-providers`. It performs no I/O: the server supplies an async
transport and the study tool a blocking one.

| Capability | Provider (priority order) | Query sent |
| --- | --- | --- |
| Artist identity | MusicBrainz search | the artist name |
| Artist details (area, tags, Wikidata link) | MusicBrainz | MBID |
| Artist recordings, to tell homonyms apart | MusicBrainz | MBID |
| Similar artists | ListenBrainz labs dataset | MBID |
| Radio recordings | LB Radio by artist | MBID and mode |
| Recording details (title, credits, length, release, cover) | ListenBrainz metadata | up to 50 recording MBIDs |
| Store artist profiles, for the calendar | iTunes Search API | the artist name and the storefront |
| Release calendar | iTunes Search API lookup, then MusicBrainz release groups | store artist id and storefront; MBID |
| Songs of a release | iTunes Search API lookup, then MusicBrainz releases | store release id and storefront; release-group MBID |
| Releases that carry a song, for the album of a single (#85) | iTunes Search API | title, artist and the storefront |
| Cover | Cover Art Archive | release-group MBID |
| Artist photo with licence | Wikidata P18, then Wikimedia Commons | Wikidata item, then file name |

In the library, an artist's photo is looked for first on YouTube Music, through the helper and not
through this engine: see [Server](server.md). Unlike the ones of Commons, those photos carry no free
licence. They are kept on the installation's own server for its own accounts, and shown with a link
to the artist's channel.

- **What leaves the server.** A `Query` can only hold an artist name, a validated MBID, a Wikidata
  item, a Commons file name, or a store artist or release number with its two-letter storefront. Account names, listens, playlists, session or installation
  identifiers have no field. Requests are `https` GETs to the provider's own host, with only
  `User-Agent` and `Accept`. Redirects are followed only to hosts the provider allows. Cover Art
  Archive answers from `archive.org`. A test with a simulated transport checks every outgoing
  request.
- **Outcomes.** `found`; `empty` (the provider answered and knows nothing, including 404);
  `timedOut`; `denied` (401, 403, 451); `transient` (408, 425, 429, 5xx, unreachable, and iTunes'
  403, its answer to too many calls) with
  `retryAfterMs` when the provider says it; `failed` (other statuses); `malformed` (a success whose
  body lacks the documented shape); `cancelled`.
- **Resolution.** Providers are tried in priority order. A transient failure moves to the next
  one. Cancellation stops at once. The caller receives `found` with the provider, `empty`,
  `cancelled`, or `unavailable` with a reason: `disabled`, `noProvider`, `busy` or `unreachable`
  with the time to retry, `denied`, or `failed`. In every unavailable case the caller keeps the
  local library.
- **A refusal is left alone** (#52). A provider that answers 401 or 403 gets no request for an
  hour, then for twice as long each time, up to a day. An answer ends it. When a person asks for
  an update by hand, the provider gets one request more. 451 and any refusal of Cover Art Archive
  may be about one item, so they stop nothing else.
- **Quotas, shared by every account.** There is a minimum gap per provider: MusicBrainz 1.1 s,
  ListenBrainz 250 ms, Wikidata and Commons 1 s, iTunes 3.1 s (Apple asks for about 20 calls a minute). `Retry-After` and an exhausted `X-RateLimit-*` window pause the provider.
  While paused, no request is sent and the answer is `busy` with `retryAtMs`.
- **Cache, shared by every account.** It is keyed by capability and query. Answers last 30 days
  for identity, details, recordings, covers and photos; 7 days for similar artists; 6 hours for
  radio; 1 day for the calendar. "Nothing found" lasts 1–7 days. Failures and cancellations are
  never cached. The number of entries is bounded. The cache is in memory today. Persisting it,
  and serving stale answers while a provider is down, is in [Storage](storage.md): 256 MB by
  default, configurable, with stale service up to 90 days depending on the provider and the
  kind of data.
- **Switching off.** The installation can turn every outgoing request off, or one provider.
  Each person can turn off theirs, or one provider. Switched off means no request and no cached
  answer.

## Study

`cargo run -p requiem-providers --example provider_study` measures with the real network. Then
`tools/lab/provider_study.py` adds what the providers cannot measure by themselves, using YouTube
Music without an account (the Python helper of 1.0):

- whether a candidate can be played;
- which homonym the library proxy agrees with;
- independent related artists;
- releases missing from MusicBrainz.

`tools/lab/calendar_study.py` compares release calendars across MusicBrainz, the iTunes Search
API, Deezer and YouTube Music. `cargo run -p requiem-providers --example calendar_probe` reads
iTunes through the Rust adapter, to check that it parses the real answers.

Only artist names, track titles and catalogue identifiers are sent, with a generic `User-Agent`.
Artwork, previews and store links are dropped as each answer is read. Nothing measured here
authorises showing them (see *Metadata apart from media* below).

## Results of 21-12-2026

Eight seeds:
- the five of the #54 sample: C. Tangana, Recycled J, Natos y Waor, Nach and Delaossa;
- Hard GZ;
- Kase.O, a low-coverage artist of the same scene;
- Nirvana, a known homonym.

LB Radio ran with the #54 parameters (`mode=medium`, 10 artists, 5 recordings each), three times
in medium mode and once in hard mode. The seed's own recordings are excluded. Every figure below
was measured in that run; the raw reports stay in `runtime/provider-study/`.

| Seed | Other artists (3 medium runs) | Recordings | Same recordings between runs | Hard mode artists/recordings | Proposed artists from Spain | In YouTube Music's related artists | Playback verified |
| --- | --- | --- | --- | --- | --- | --- | --- |
| C. Tangana | 10/10/10 | 50/50/50 | 0 % | 8/40 | 6/30 | 0 % | 15/20 |
| Recycled J | 9/9/9 | 45/45/45 | 0–5 % | 9/45 | 17/28 | 3 % | 18/20 |
| Natos y Waor | 8/7/7 | 40/35/35 | 0–1 % | 2/10 | 11/15 | 7 % | 14/20 |
| Nach | 9/9/10 | 45/45/50 | 1–3 % | 8/40 | 21/24 | 16 % | 18/20 |
| Delaossa | 9/9/9 | 45/45/45 | 0–1 % | 3/15 | 15/22 | 5 % | 13/20 |
| Hard GZ | 2/1/1 | 10/5/5 | 0 % | 0/0 | 4/4 | 0 % | 10/10 |
| Kase.O | 10/10/9 | 50/50/45 | 0 % | 9/45 | 22/32 | 12 % | 13/20 |
| Nirvana | 9/10/10 | 45/50/50 | 0 % | 9/45 | 0/32 (US 19, UK 9) | 16 % | 8/20 |

How to read the columns:
- **Proposed artists from Spain.** The artist area from ListenBrainz, counting Spanish regions
  and cities as Spain. It is a rough proxy for the scene.
- **Playback verified.** 20 recordings per seed, fixed by hash. Three levels are told apart:
  - **metadata match:** a YouTube Music song result, among the first ten, has the same base
    title, the same version (live, remix, acoustic, sped up… must agree), a credited artist and
    a length within 15 s. The search marks a result `isAvailable` and gives it a `videoId`.
  - **available on the service:** the song page says the status is `OK` and audio-only playback
    is allowed.
  - **playback verified:** yt-dlp resolves the audio and the first kilobyte is served (206 on
    format 140, AAC).

  Of 150 recordings, 109 match. All 109 are available, and the first bytes of all 109 were
  served. The other 41 do not match: 30 not found, 7 with another length, 4 another version
  (live, remix). The matcher is strict: one checked miss, *La bien paga* by Kutxi Romero, is
  credited to LosDelGas on YouTube Music. So 73 % is a lower bound. The first count of the day
  (110) took live versions as originals and disabled results as playable. The corrected
  analysis has regression tests (`tools/lab/test_provider_study.py`).

**Identity.** MusicBrainz found every seed.
- Nach and Nirvana have three exact-name artists each. The best score picked the Spanish MC
  and the US band.
- The song titles of the YouTube Music page confirmed the choice for 6 of 8 seeds. Kase.O
  and Nirvana had no shared title, because a recording browse returns only 100 recordings in
  no useful order. They are reported as *no library evidence*, not as confirmed. Two homonyms
  with the same number of shared titles are reported as *tied* and neither is chosen. That did
  not happen in this sample, but it is covered by a test. Titles from the library are weak
  evidence this way.

**Similar artists (labs).** It answered for 7 of 8 seeds and was empty for Hard GZ. LB Radio
draws from the same data, so it is not an independent check of affinity.

**Affinity.** LB Radio stays near the scene for Nach (21 of 24 from Spain) and less for
Recycled J and Delaossa. It also proposed, among others:
- for Recycled J: Linkin Park, Sia, Khalid and Travis Scott;
- for Natos y Waor: Arctic Monkeys and Bullet for My Valentine;
- for Kase.O: Guns N' Roses, The Rolling Stones and The Strokes;
- for C. Tangana, in a first run: Doja Cat and Dua Lipa.

MusicBrainz tags do not help filter: all seeds except C. Tangana, Nach and Nirvana have none,
and Nirvana's mix grunge with "psytrance" and "new age".

**Stability and novelty.** Two medium runs share 0–5 % of recordings and 0–33 % of artists. The
radio gives variety on each call, not a reproducible list. Hard mode loses most candidates for
small artists: Natos y Waor 2 artists, Delaossa 3, Hard GZ none.

**Recording details.** ListenBrainz knew 1,339 of 1,350 recordings asked (99.2 %), with length
for 92.6 % and a cover for 83.6 %, at 50 recordings per request.

**Release calendar: MusicBrainz.** MusicBrainz lacks most recent Spanish rap. Of the releases
dated 2025 or later on each YouTube Music artist page, MusicBrainz has no release group with the
same title for:

| Recycled J | Natos y Waor | Nach | Delaossa | Hard GZ | Kase.O | C. Tangana |
| --- | --- | --- | --- | --- | --- | --- |
| 10 of 12 | 10 of 11 | 8 of 10 | 8 of 10 | 9 of 11 | 2 of 4 | 0 of 1 |

Three were checked by hand with a release-group search: *MADRIZ*, *LACOSTA 2.5* and *Ruido*.

**Covers.** Cover Art Archive has a front cover for 33 of the 40 latest release groups.

**Photos.** Counted once per artist, whichever seeds proposed them: of 162 unique artists, 126
have a Wikidata item and 116 have a photo. Every photo found carries a free licence (CC BY,
CC BY-SA, CC0 or public domain), almost all requiring attribution. None of the five artists of
the Hard GZ seed has one. (The first count, 138 of 198, counted an artist again for each seed
that proposed it.)

**Requests, errors and latency** (449 requests to the providers, 166 to YouTube Music):

| Provider | Requests | Errors | p50 | p95 |
| --- | ---: | --- | ---: | ---: |
| MusicBrainz | 77 | 37 × 503 (with the 1.1 s gap) | 94 ms | 718 ms |
| LB Radio and metadata | 63 | none | 362 ms | 966 ms |
| ListenBrainz labs | 8 | none | 309 ms | 476 ms |
| Cover Art Archive | 38 | 7 × 404 (no cover) | 1.8 s | 9.7 s |
| Wikidata | 142 | 16 × 429 | 188 ms | 279 ms |
| Wikimedia Commons | 121 | 5 × 429 | 166 ms | 251 ms |
| YouTube Music (helper) | 166 | none | 425 ms | 926 ms |

- An earlier run the same morning lost half the seeds. For about 25 minutes, MusicBrainz and
  then ListenBrainz timed out, reset connections or answered 503 to this network, even at one
  request every 5 s. Whether that was a general overload or a limit on this address could not
  be established.
- The ListenBrainz lookup by artist and recording name would identify an artist from a library
  song in one request, but it answers 401 without a token.

**Requests per candidate.** LB Radio plus metadata took 63 requests for 1,380 proposed entries,
0.05 per candidate. Identity costs 3–7 MusicBrainz requests per artist, cached for 30 days.
Checking playability takes one helper search per candidate, plus a song page and a yt-dlp
resolution for the ones that match: about 3 requests per verified candidate. Photos took 263
requests for 162 unique artists.

## Release calendar: iTunes Search API against Deezer (#89)

Measured on 21-12-2026 with `tools/lab/calendar_study.py`. Repeated runs gave the same counts.
- **Sources:** iTunes `search` and `lookup` (country ES, `limit=200`, one call every 3.2 s);
  Deezer `search/artist` and `artist/{id}/albums`, the route of the 0.X calendar; YouTube Music
  artist pages, with the publish date of each recent release's first track; MusicBrainz.
- **How releases are counted.** A release is identified by its base title: no `- Single`, no
  `(feat. …)`. No source is ground truth, so the reference is the union of the four.
- **What counts as recent.** A release is recent when the *earliest* date any source gives it
  is from 2025 on. That makes 110 releases for the eight seeds.
- **A correction.** A first count took any source's date and found 149: it counted 39 old records
  as new, because Deezer dated them 2026. The corrected rule has a regression test.

**The 47 entries missing in MusicBrainz.** These are the releases listed above, 41 distinct
ones, because six singles appear under both Recycled J and Natos y Waor.

| Source | Entries with a full date | Distinct releases |
| --- | ---: | ---: |
| iTunes | 46 of 47 | 40 of 41 |
| Deezer | 39 of 47 | 33 of 41 |

The one iTunes lacks is *5 Gramos de Resentimiento #2 (feat. El Kanka)* by Nach. Only YouTube
Music lists it.

**Coverage of the 110 recent releases.**

| Source | Known, with a full date |
| --- | ---: |
| iTunes | 109 (99 %) |
| YouTube Music: the year from the page, the day from the first track's publish date | 91 (83 %) |
| Deezer | 84 (76 %); for Nach 2 of 20 |
| MusicBrainz | 10 (9 %); 11 known |
| iTunes and YouTube Music together | 110 (100 %) |

The 110 include the five singles of other artists that iTunes files under Nach (see
*Homonyms*), so the real count is 105. iTunes misses one of those, the one only YouTube Music
lists.

**Dates.**
- **iTunes and MusicBrainz** agree within one day for 9 of the 10 recent releases they share.
- **iTunes and YouTube Music** agree within one day for 82 of 90. YouTube's day is the
  first track's publish date, which is earlier when that track came out first as a single.
  Apple stamps a release at midnight in Cupertino (07:00 or 08:00 UTC), or at 00:00 UTC, so the
  date part is the day in Spain. YouTube's timestamps are converted to Madrid time
  (2026-12-10T15:00-08:00 is the 11th).
- **iTunes and Deezer** agree within one day for 77 of 84 recent releases.
- **Deezer re-dates older records.** It gives **2026-01-28** to 45 records that iTunes dates
  2020–2025, nearly all of Hard GZ's catalogue, as if they had been uploaded again. 0.X already
  checks this case against MusicBrainz (*Mar y Tierra*, 2022).

**Original dates and reissues.** Against the release groups MusicBrainz also has:

| | Compared | Same year | Later | Later by more than one year |
| --- | ---: | ---: | ---: | ---: |
| iTunes | 192 | 184 | 7 | 2 |
| Deezer | 182 | 152 | 28 | 23 |

- iTunes keeps the original date except for real new editions. The two cases are *Live at the
  Paramount* (2019 video) and the 25th-anniversary *MTV Unplugged*.
- The ℗ year of the store record never gave the original date of a late release (0 of 7). It is
  not a fallback.

**Singles and kinds.** Of iTunes' 111 recent releases of the chosen profiles, 102 are singles
(`- Single`), 2 EPs and 7 albums. Spanish rap publishes mostly singles, so a calendar of albums
alone would miss nearly everything.

**Collaborations.**
- Each profile also lists records where the artist is a guest or one of several credited
  artists: *Kensi & Nach*, *Space Hammu, Raggio, Delaossa…*, *Psicohiphópatas… feat. Kase.O*.
- Of the 15 recent releases only iTunes knows, 10 are of this kind. The other sources do not
  list them under the guest.
- Nearly all are legitimate. The credit tells them apart, so they can be shown as
  collaborations. One probably is not: *Shukura* (see *Homonyms*).

**Homonyms.**
- Five of eight seeds have several exact-name iTunes profiles. Nach has 16, Nirvana 11 and
  Kase.O 6, once case, spaces and punctuation are ignored. The profile is chosen by the base
  titles it shares with MusicBrainz and YouTube Music. That chose the right one for all eight
  seeds, with no tie.
- **iTunes also mixes homonyms inside one profile.** The profile of Nach the Spanish MC
  (212416329) lists five singles of other artists called Nach: *Sain et sauf* (French pop,
  ℗ Nåch), *vermont evening*, *overstimulation*, *illusion/delusion* (℗ nach) and *Bruno
  Fernandes - EP* (℗ BDNC). Choosing the profile does not protect against that.
- Three signals together catch exactly those five and nothing else in the sample:
  - only the store knows the release;
  - it is credited to the artist alone;
  - its copyright holder appears in none of the artist's corroborated releases.

  A release with all three is *unconfirmed*, and unconfirmed releases are hidden by default
  (decision of 21-12-2026). The ℗ holder is one confidence signal among several. It never hides
  a release on its own: a corroborated release with an unknown holder stays confirmed. The rule
  has regression tests. It does not catch *Shukura (feat. Nach)*, credited to SamiiRR
  and filed under "Africana", which is probably another Nach.
- Deezer is no better. Its "Nach" with most fans (214,992) is the French singer, with
  *PEAU NEUVE*. The MC has 95,913. **0.X picks the most-followed exact name, so its calendar for
  Nach shows the French singer's records.** The fix belongs to 1.0 (#89); production is not
  changed.

**Pagination and limits.**
- `lookup` returns at most 200 collections, in no date order, and has no `offset`.
  `sort=recent` changes nothing for albums.
- Without `limit=200` the default is 50 collections, and it lost the latest releases of four
  profiles: C. Tangana after 2023, *IMPAGABLES* (11-12-2026) of Recycled J and Natos y Waor, and
  Nach after May 2026.
- No seed reached 200. Of 20 artists of large labels, Taylor Swift did. For such a profile,
  `entity=song&sort=recent` lists recent songs first. Kept only when credited to the artist, it
  can complete the page.
- `search` with `attribute=artistTerm` was worse than `lookup` for every artist tried.
- iTunes answered `Cache-Control: max-age=86400`, which matches a daily refresh.

**Future releases.** No source listed a release dated after 21-12-2026:
- none of the eight seeds, in iTunes, Deezer or YouTube Music;
- none of 20 artists of large labels (Taylor Swift, Bad Bunny, ROSALÍA, Coldplay, Metallica,
  Quevedo…), in iTunes or Deezer.

Pre-orders cannot be counted on: the calendar shows a release from its day on.

**Cost.** Per artist:
- iTunes: one search, plus one lookup per exact-name profile. 91 requests for the eight seeds,
  p50 between 167 and 385 ms and p95 under 1.8 s across runs. One timeout in three runs.
- Deezer: 23 requests, no error (p50 203 ms).
- YouTube Music: 211 requests, because the full date needs a song page per release.

A daily refresh for 200 followed artists with two profiles each is 600 iTunes calls: 32 minutes
at Apple's pace, shared by every account.

### Terms of use (read on 21-12-2026)

- **Apple, iTunes Search API** (performance-partners.apple.com/search-api):
  - There is no key and no registration.
  - Apple asks for "approximately 20 calls per minute (subject to change)" and says "Large
    websites should set up caching logic for the search and lookup requests".
  - Use is "only to promote store content and not for entertainment purposes".
  - The defined **Promo Content** is media: "previews of songs and music videos, and album art".
    It must be shown next to a store badge that links to the store. Previews need the
    attribution "provided courtesy of iTunes" and must be "streamed only, and not downloaded,
    saved, cached".
  - Plain metadata (names, dates, track counts) is not in that definition, but the page does not
    exempt it either. Whether a self-hosted calendar is "promoting store content" is a reading
    the project must make, and record, before relying on it.
- **Deezer** (developers.deezer.com/termsofuse, updated 27-10-2026):
  - Use is limited to "private, personal and non-commercial purpose(s)".
  - It forbids extracting Content "to make a separate database" and making "any local copy of
    any Content", and Content includes metadata. A persistent calendar cache built from Deezer
    contradicts these terms, whatever the date its anonymous access ends. The terms give no such
    date. The January 2027 date comes from a Deezer community post cited in #59.

### Metadata apart from media

- This study authorises nothing beyond metadata.
- The Python study and the Rust adapter drop artwork, preview and store link fields as they
  read each answer. The Rust types (`StoreRelease`) have no field for them, and a test checks
  that none survives into the cache.
- Showing Apple artwork or playing previews needs its own decision under Apple's Promo Content
  terms (badge, link, attribution). That decision belongs with covers (#51), not here.

### Direct integration in Rust

`crates/requiem-providers` has a working adapter (`adapters/itunes.rs`):
- **Capability `StoreArtists`:** name and storefront → exact-name candidates.
- **Capability `ReleaseCalendar`:** store artist number and storefront → releases, with
  `truncated` when the page is full. `StoreSongs` asks the same profile for its latest songs, each
  with its release: the songs of the newest releases, and the releases a full page left out.
- **Capability `ReleaseTracks`:** store release number → its songs in order.
- **Fields:** id, title without the store suffix, kind, day, track count, credit, credited
  artist id, ℗ year and ℗ holder. Of a song: title, credit, disc, position, length and day.
- **The day of a release is sometimes one day early.** On 22-12-2026, 6 of the 57 releases of one
  profile that could be compared with their songs were dated the day before. The songs carry the
  right day (a Friday or a Tuesday), so the calendar takes theirs when it is exactly one day later.

Broker policy:
- one request every 3.1 s for the whole installation;
- 30 days for profiles and 1 day for calendars;
- every account shares the same cache entries;
- a person who turns iTunes off sends it nothing;
- MusicBrainz still answers the calendar by MBID.

The probe `calendar_probe` read the eight seeds through it (48 requests, all 200, p50 517 ms).

Persistence and shared updates are in the storage design ([Storage](storage.md)):
- a daily refresh per artist, not per person;
- the store profile confirmed against the MBID and stored with its evidence;
- releases with a status of confirmed, unconfirmed or reissue;
- stale answers served while a provider is down.

MusicBrainz stays as the complementary source for three things:
- the MBID that ties a store profile to the library;
- the check of re-dated records;
- the recording and track order of a release.

## Decision per capability

Decisions of 21-12-2026, after the review of the first results:
- **ListenBrainz** may use one optional token per installation, once its terms of use are
  checked. It is never required.
- **MusicBrainz** gets a persistent cache and works degraded during its outages.
- **LB Radio** is a complementary source of candidates. The Rust engine decides affinity with
  its own rules.
- **Last.fm** is out.
- **Calendar:** losing most releases, or showing only years, is not accepted.

Decision of 22-12-2026:
- **iTunes is adopted for the calendar** by the project's owner, knowing the reading of the terms
  below. Apple's page allows the API "only to promote store content and not for entertainment
  purposes", and says nothing about plain metadata. Whether a self-hosted calendar fits is not
  settled by the text: this is a decision to accept that risk, not a claim that the terms allow it.
  - Only names, dates, kinds, track counts, lengths and ℗ lines are used. No artwork, preview or
    store link is read, kept or shown.
  - The request rate stays under the one Apple asks for, and answers are cached for every account.
  - It can be turned off without losing the calendar: `MUSIC_DISABLED_PROVIDERS=itunesSearch`
    leaves MusicBrainz alone, with far fewer releases.

| Capability | Decision | Why, and what remains |
| --- | --- | --- |
| Artist identity | MusicBrainz, cached persistently | Found 8 of 8, homonyms included, and is the key the library and ListenBrainz share. It is unreliable from one address: nearly half its answers (37 of 77) were 503, and it had an outage. Answers persist and are served stale, marked with their age, while it fails ([Storage](storage.md)). Honour `Retry-After`. The ListenBrainz lookup could identify an artist in one request with the optional installation token, after its terms are checked. |
| Similar artists | ListenBrainz labs, as a secondary signal | 7 of 8. It is a labs endpoint, without a stability promise, and not independent of LB Radio. |
| Radio candidates | LB Radio, medium mode, a complementary source | Coverage holds for 7 of 8 seeds. Affinity does not: clearly foreign artists appear for most Spanish rap seeds, and hard mode empties small artists. The engine of #54 scores each candidate with its own rules (local listening, labs similarity, availability). It caches the chosen batch, because the radio changes on every call. |
| Recording details | ListenBrainz metadata | 99 % known, with lengths and covers. |
| Playability | Helper search (YouTube Music), verified | 109 of 150 match. All 109 were available and served their first bytes. Check before queueing: a recording MBID is not something to play, and a metadata match is not a verified play. |
| Release calendar | **iTunes Search API as the main provider, MusicBrainz as the cross-check, YouTube Music to corroborate and for covers** (adopted on 22-12-2026, #89). Unconfirmed releases hidden. | Coverage: 109 of 110 recent releases with a full date, against 84 for Deezer and 10 for MusicBrainz. It keeps original dates, while Deezer re-dated 45 records. **Terms:** see the decision above. **Identity:** the store profile is linked to the MBID by shared titles, and releases from homonyms mixed into the profile stay unconfirmed. **Gaps:** a full 200-collection page is completed with the profile's latest songs. What only YouTube Music lists is still missed (1 of 110): it gives no day without one more request per release. Deezer is not a fallback: its terms forbid the persistent copy a shared calendar needs, and it shows the wrong Nach in 0.X. |
| Covers | Cover Art Archive, then the helper's thumbnails | 33 of 40. Slow tail (p95 9.7 s): a short timeout and the cache matter more than retries. Apple artwork is not a cover source until its Promo Content terms are decided (#51). |
| Artist photos | Wikidata and Commons, with attribution shown | 116 of 162 unique artists, all freely licensed. Wikidata answered 429 to 11 % of requests at a 100 ms gap, so the gap is one second. No photo, no fallback image. Used by the library's artists since #51 ([Server](server.md)). |
| Last.fm | Out | Decision of 21-12-2026. |

# Recommendation rules

[Plan index](README.md) · Engine [#87](https://github.com/davalonie/requiem/issues/87) · Providers [Providers](providers.md) · Lists [#88](https://github.com/davalonie/requiem/issues/88)

`crates/requiem-engine` decides which recordings fit a radio, a generated list or the end of a
queue, in which order, and why. It is deterministic and has no model, training or I/O:

- the server gives it the account's history, the candidates, the time and a seed;
- the same inputs give the same answer;
- every pick carries the rules that placed it;
- the answer counts what was left out, by rule.

Locating and playing the audio come afterwards (#82, #83).

## Inputs

- **Taste.** One account's listens and marks, read for one request (`server/src/recommend.rs`).
  - Listens: each play's report, resolved as the summaries read it (#80), with its time.
  - Marks: favourites and ratings of tracks outside Navidrome.
  - Navidrome's own favourites and ratings are added by the route that calls the engine.
  - Artist taste halves every 90 days.
  - A gap of more than 30 minutes starts a new listening session.
- **Context.** The seed artists, and the artists related to them:
  - similar artists, with the provider's score divided by its best score for that seed;
  - artists proposed by radio, without a score.
- **Candidates.** From the library, the history and the providers of #86.
- **The request.** Profile, size, the entries already queued, the allowed sources, blocks and
  this session's outcomes.

## Rules

1. **One recording, one proposal.** These are the same recording:
   - the same MusicBrainz recording;
   - the same ISRC and version;
   - the same title, version and main artist, where one credit is the other's plus guests,
     and lengths within 3 s when both are known.

   A live take, a remix, an acoustic version or a re-recording stays a different recording.
   The text keys are 0.X's (`homelab/matcher.py`), checked against it. A library copy stands
   for the recording only when it is that same recording. Otherwise every allowed source counts
   the same.
2. **Never relaxed:**
   - the allowed sources;
   - blocked songs (with every copy) and blocked artists;
   - entries already queued;
   - the song a song radio starts from, with its copies;
   - a song skipped in this session.

   Blocks shape suggestions only: a blocked song still plays when chosen by hand.
3. **Context, never relaxed.** A proposal stays when any of these holds:
   - its artist is a seed;
   - the provider's similarity is at least 0.5;
   - the account's sessions pair it with a seed at least 3 times and in 20 % of the seed's
     sessions.

   Otherwise two independent pieces of evidence must agree:
   - a provider proposal (similar or radio, which come from the same data);
   - the seed's country;
   - at least 2 shared sessions.

   An artist with the seed's name but another MBID is a different artist.
4. **Score**, each part from 0 to 1:

   | Part | Weight | Value |
   | --- | ---: | --- |
   | context affinity | 0.45 | 1 for a seed artist; otherwise 0.5 × similarity (0.4 for radio alone) + 0.2 × same country + 0.3 × shared sessions |
   | taste | 0.25 | the account's weighted plays of the artist against its most played, minus 0.15 per counted skip of that artist in this session (at most 3) |
   | marks | 0.15 | 1 for a favourite, (stars − 3) / 2 for a rating |
   | rediscovery | 0.10 | 1 for a known song not heard for 60 days |
   | jitter | 0.05 | from the seed, for variety between equal songs |
5. **Mix.** A song this account has heard, or marked as favourite, is *known*; any other song
   is *new*. Each profile aims at a share of known songs:
   - Familiar: 80 %.
   - Balanced, the default: 50 %. It adapts to the session by a quarter of the difference
     between the skip rates of new and known songs, between 30 % and 70 %. It needs three
     outcomes of each kind.
   - Discovery: 20 %.
6. **Repetition.**
   - A known song played in the last 18 hours waits.
   - One artist appears at most a quarter of the list (at least 2), and a seed artist at most
     a third.
   - Two songs in a row by one artist are avoided while another option fits.
7. **Relaxing, in this order:** the mix, a recently played song, the artist limit. Each pick
   that needed one says so. Context and blocks are never relaxed: a short list is better than
   a broken rule.
8. **Skip bursts.** A skip less than 10 s after another skip is navigation. Only the first
   skip of a burst counts: five quick skips are one opinion, not five.

## Measured

**Acceptance tests.** `cargo test -p requiem-engine` runs them with a fixed seed:
- an artist radio and a song radio;
- a beginner, a veteran account and a scarce library without network;
- two accounts with the same candidates;
- skip bursts, homonyms, blocks and sources.

`server/src/recommend` tests that each account reads only its own history and marks.

**Real provider answers.** `cargo run -p requiem-engine --example radio_study --
runtime/provider-study/rust-2026-12-21.json` applies the rules to the answers of
21-12-2026 (first medium LB Radio run, 20 picks):

| Seed | Candidates | Out of context | Picks from the seed's country |
| --- | ---: | ---: | ---: |
| C. Tangana | 54 | 19 | 16/20 |
| Recycled J | 49 | 24 | 18/20 |
| Natos y Waor | 44 | 9 | 20/20 |
| Nach | 49 | 0 | 19/20 |
| Delaossa | 49 | 19 | 20/20 |
| Hard GZ | 15 | 0 | 15/15 |
| Kase.O | 54 | 19 | 20/20 |
| Nirvana | 49 | 5 | 20/20 |

- **Left out:**
  - C. Tangana: Doja Cat, Dua Lipa and Arctic Monkeys.
  - Natos y Waor: Christina Aguilera and Bullet for My Valentine.
  - Kase.O: Eminem, Guns N' Roses and Arctic Monkeys.
  - Delaossa: Mac Miller, Run the Jewels and Clairo.
- **Limits of the rule:**
  - It also leaves out artists of the wider Latin scene: Ozuna for C. Tangana; Bad Bunny,
    Bizarrap and Feid for Recycled J.
  - It keeps Spanish artists of other styles, because the country is a coarse signal: WarCry
    and Mägo de Oz stay in Nach's radio.
  - The provider layer does not yet resolve a city or region to its country. The study maps
    the areas of this sample by hand.

**Scale.** 100,000 listens over 5,000 tracks and 800 artists, then a 50-song radio from 1,000
candidates with 800 related artists (`recommend::tests::taste_at_scale`).
- Reading the taste takes 177 ms; SQLite's own scan is about 70 ms of it.
- Selecting takes 7.8 ms.
- Peak memory grows by 14.6 MB.
- The build was optimised without LTO, to keep the build's own memory low. The release build
  with LTO was not measured.
- Indexing the artists once per request took selection from 1 s to these 7.8 ms.

## Generated lists (#88)

Inicio's lists, built by `server/src/home` with the providers of #86 and this engine. 0.X took
them from Aurral; the rules below keep 0.X's behaviour where it had one.

- **The profile** (`home::profile`).
  - **Seeds:** the month's five most listened artists, completed with the ones chosen in the
    welcome: what a person hears takes their place. A shared credit («A, B», «A feat. B») gives
    each artist, only when the split reads the credit the same way.
  - **Identity:** the MusicBrainz id the seed's own songs carry, when exactly one. Otherwise a
    MusicBrainz artist with exactly that name whose recordings include a title this account
    heard. A chosen artist brings the titles of its YouTube Music page instead. A name alone
    never identifies: homonyms stay `ambiguous`, more than eight candidates too.
  - **Similar artists:** ListenBrainz's labs dataset, at most ten per identified seed, scored
    against that seed's best match. One below 0.5 must share the seed's country or a genre in
    MusicBrainz; an unknown country excludes nobody. Few people listen to a small artist, and the
    mainstream they also hear scores like its own scene: for Natos y Waor, Christina Aguilera
    0.36 and Gata Cattana 0.28 (22-12-2026).
  - **State:** `ready`, `no_similar_results`, `insufficient_profile` or `unavailable` (a
    provider failed, or the person or the installation turned providers off). «What is missing»,
    below, says how each one ends.
  - It is rebuilt on each update; the provider answers it uses are cached (`cache.db`).
- **«Requiem semanal».** Offered (`inactive`) once a seed is identified, built once the person
  activates it.
  - LB Radio (`medium`) gives up to 50 recordings per seed; their titles, credits and lengths
    come from ListenBrainz's metadata, 50 at a time.
  - The engine picks up to 100 with the Discovery profile and a seed that changes weekly.
  - The picks are located in order until the list is full. A proposal already located last
    time is reused.
  - Its report counts every proposal: `proposed`, `eligible`, `reused`, `local`, `external`,
    `no_source`, `provider_error`, `duplicate`, `over_limit` and `listed`.
  - A pass without songs never replaces a playable list.
- **«Mix *artist*».** One per identified seed with similar artists, rebuilt weekly: up to three
  songs by each of its first ten similar artists, taken in turns. A song is credited to the
  artist, found in the library first, then on YouTube Music. A mix whose seed left the
  ranking is removed.
  - YouTube Music finds songs by name, so they may be a homonym's. When MusicBrainz knows 20 to
    100 recordings of the artist and none of the found titles is there, its songs are left out.
    An artist that returns few titles can be left out by mistake.
- **«Mix diario».** Chosen again each day of the person's calendar, by the engine, from what is
  already stored: it asks no provider.
  - Known songs: the past year's listens and the favourites, Navidrome's included. New ones: the
    songs of the other generated lists.
  - The person's profile (Familiar, Balanced or Discovery) sets the share of each.
  - The day and the account seed the choice, so repeating an update changes nothing. Asking for
    it gives other songs. Yesterday's are left out while enough others remain.
- **«Mix *genre*».** Weekly, up to three, or up to five when chosen in the welcome. The families
  and the MusicBrainz genres each one covers are in `home::genres`.
  - Its artists are the seeds and similar artists whose two main genres include it, three at
    least unless it was chosen; up to three songs each, in turns.
  - A chosen genre with less than half a list is completed with ListenBrainz's popular
    recordings of that genre, at most two by one artist. ListenBrainz took 8 to 9 s to answer,
    and once more than 25 s (22-12-2026): it is asked twice, and a list left short by a failure
    is made again minutes later.
- **«Radar de novedades».** Every Friday, from the releases the calendar (#89) shows as already
  out: the first songs of each, in turns. It is made when the calendar ends its pass. A quiet
  week keeps the last one, for up to four weeks.
- **The artists row:** up to twelve similar artists, each with the YouTube Music channel of
  exactly that name.
- **From the history**, without providers: «En bucle» (played at least three times in the last
  30 days) and «Vuelve a escuchar» (played at least three times, not in the last 60 days).
  Each needs five songs; an external song stays only while its source may stream.
- **Favourites** stay the live «Tus favoritos» view; there is no generated copy.
- **The welcome.** An account without listens may name up to ten artists, genres and a profile.
  Everything is optional, and nothing is downloaded.
- **Locating a proposal** (0.X `_acceptable`). The matcher's recommended candidate, or
  nothing. A candidate with the exact title and version whose credit only adds guests is the
  same proposal, unless several such candidates differ in length by more than three seconds.
- **Size:** `MUSIC_GENERATED_PLAYLIST_SIZE`, 10 to 50 songs (30).
- **What is missing, and when it is tried again** (#52). 0.X showed a provider's refusal as an empty
  profile and updated every five minutes for as long as anything was missing. In 1.0
  `/api/home/playlists` adds `status.reason` when a provider left something out, and Inicio says so
  in the person's language:

  | Case | Profile | `reason` | Next update |
  | --- | --- | --- | --- |
  | Nothing listened to, or no artist identified | `insufficient_profile` | none | With the first listen; later ones, at most every five minutes |
  | Nobody like the listened artists | `no_similar_results` | none | The next day |
  | Providers switched off | `unavailable` | `disabled` | As soon as they are switched on |
  | Providers that refuse the server | `unavailable` | `denied` | The next day |
  | Providers that ask to wait | `unavailable` | `limited` | After 5 minutes, then twice as long each time, up to 6 hours |
  | Providers out of reach | `unavailable` | `failed` | The same |

  - The profile can be `ready` and still carry a `reason`: one provider failed and another did not.
  - The person can always ask by hand, once a minute.
  - An empty weekly list also waits for the next day.
- **What was listed stays while it can play.** A pass that finds nothing keeps the stored lists.
  Each update first asks the library for the songs in them, four at a time, and takes out the
  deleted ones, those in a library the person no longer has, and those from a source no longer
  allowed. The lists from the history and the daily mix leave them out too. A library that does not
  answer takes nothing away.

## Radios and the end of a queue (#63)

One path in `server/src/home/radio.rs`, over this engine:

- **What it is about.** «Radio de la canción» starts from a song, «Radio del artista» from a
  name, and the end of a queue from the song that ended. At most three artists of a shared
  credit are seeds.
- **What it chooses from:**
  - the seeds' songs in the library;
  - the «Mix *artist*» lists about a seed. The other lists mix several kinds of music and say
    nothing about it;
  - the past year's listens;
  - YouTube Music's own radio of the song, or of two songs of the artist, and the library's
    copies of what it proposes.
- **What fits.** An artist of those mixes or of YouTube Music's radio counts as similar to the
  seed, at 0.5: both were made for it. Everything else needs the evidence of rule 3. When
  nothing fits, the radio is short and the queue ends. 0.X filled the batch with any list.
- **Asking outside.** A radio always asks YouTube Music. The end of a queue asks only when what is
  stored gives fewer than five songs or fewer than three artists. An answer serves for six hours.
- **It writes nothing**: no list, listen or statistic.

## Not recommending (#87)

A person can leave out a song or an artist, from the song's menu or the artist's page. Ajustes
lists them, with «Volver a recomendar».

- **An artist** is left out alone and as a guest, by the names its credit reads as. «Tyler, The
  Creator» needs both, so «Tyler» stays. Homonyms cannot be told apart: a block is a name.
- **A song** is left out in every copy of the recording (rule 1). A live take or a remix stays.
- **Where it applies:** generated lists, the artists row, «Novedades para ti», radios and the end of
  a queue. Blocked artists are not seeds either. Searching, playing by hand, playlists and the
  history do not change.
- **At once.** Blocking takes the songs out of the stored lists. Allowing again counts from each
  list's next update.
- **Kept** per account in `account_settings` (`setting:home_blocks`), 500 songs and 500 artists.

## Not yet

- Ratings of library songs that are not favourites do not count: Navidrome has no call that
  lists them.
- Reading the taste is not cached. If those routes ask for it often, they should keep a
  bounded per-account cache, invalidated by a new listen.

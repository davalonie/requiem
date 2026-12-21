# External music providers

[Plan index](README.md) · Contract and study [#86](https://github.com/davalonie/requiem/issues/86) · Engine [#54](https://github.com/davalonie/requiem/issues/54) · Photos [#51](https://github.com/davalonie/requiem/issues/51)

The recommendation engine of #54 needs facts that the local library lacks: who an artist is, which
artists are near, which recordings to propose, covers, photos and new releases. This page fixes the
contract every provider follows and records what the free providers deliver. The engine itself is
not built yet.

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
| Release calendar | MusicBrainz release groups | MBID |
| Cover | Cover Art Archive | release-group MBID |
| Artist photo with licence | Wikidata P18, then Wikimedia Commons | Wikidata item, then file name |

- **What leaves the server.** A `Query` can only hold an artist name, a validated MBID, a Wikidata
  item or a Commons file name. Account names, listens, playlists, session or installation
  identifiers have no field. Requests are `https` GETs to the provider's own host, with only
  `User-Agent` and `Accept`. Redirects are followed only to hosts the provider allows. Cover Art
  Archive answers from `archive.org`. A test with a simulated transport checks every outgoing
  request.
- **Outcomes.** `found`; `empty` (the provider answered and knows nothing, including 404);
  `timedOut`; `denied` (401, 403, 451); `transient` (408, 425, 429, 5xx, unreachable) with
  `retryAfterMs` when the provider says it; `failed` (other statuses); `malformed` (a success whose
  body lacks the documented shape); `cancelled`.
- **Resolution.** Providers are tried in priority order. A transient failure moves to the next
  one. Cancellation stops at once. The caller receives `found` with the provider, `empty`,
  `cancelled`, or `unavailable` with a reason: `disabled`, `noProvider`, `busy` with the time to
  retry, or `failed`. In every unavailable case the caller keeps the local library.
- **Quotas, shared by every account.** There is a minimum gap per provider: MusicBrainz 1.1 s,
  ListenBrainz 250 ms. `Retry-After` and an exhausted `X-RateLimit-*` window pause the provider.
  While paused, no request is sent and the answer is `busy` with `retryAtMs`.
- **Cache, shared by every account.** It is keyed by capability and query. Answers last 30 days
  for identity, details, recordings, covers and photos; 7 days for similar artists; 6 hours for
  radio; 1 day for the calendar. "Nothing found" lasts 1–7 days. Failures and cancellations are
  never cached. The number of entries is bounded.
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

Only artist names, track titles and catalogue identifiers are sent, with a generic `User-Agent`.

## Results of 21-12-2026

Eight seeds:
- the five of the #54 sample: C. Tangana, Recycled J, Natos y Waor, Nach and Delaossa;
- Hard GZ;
- Kase.O, a low-coverage artist of the same scene;
- Nirvana, a known homonym.

LB Radio ran with the #54 parameters (`mode=medium`, 10 artists, 5 recordings each), three times
in medium mode and once in hard mode. The seed's own recordings are excluded. Every figure below
was measured in that run; the raw reports stay in `runtime/provider-study/`.

| Seed | Other artists (3 medium runs) | Recordings | Same recordings between runs | Hard mode artists/recordings | Proposed artists from Spain | In YouTube Music's related artists | Playable sample |
| --- | --- | --- | --- | --- | --- | --- | --- |
| C. Tangana | 10/10/10 | 50/50/50 | 0 % | 8/40 | 6/30 | 0 % | 15/20 |
| Recycled J | 9/9/9 | 45/45/45 | 0–5 % | 9/45 | 17/28 | 3 % | 19/20 |
| Natos y Waor | 8/7/7 | 40/35/35 | 0–1 % | 2/10 | 11/15 | 7 % | 14/20 |
| Nach | 9/9/10 | 45/45/50 | 1–3 % | 8/40 | 21/24 | 16 % | 18/20 |
| Delaossa | 9/9/9 | 45/45/45 | 0–1 % | 3/15 | 15/22 | 5 % | 13/20 |
| Hard GZ | 2/1/1 | 10/5/5 | 0 % | 0/0 | 4/4 | 0 % | 10/10 |
| Kase.O | 10/10/9 | 50/50/45 | 0 % | 9/45 | 22/32 | 12 % | 14/20 |
| Nirvana | 9/10/10 | 45/50/50 | 0 % | 9/45 | 0/32 (US 19, UK 9) | 16 % | 7/20 |

How to read the columns:
- **Proposed artists from Spain.** The artist area from ListenBrainz, counting Spanish regions
  and cities as Spain. It is a rough proxy for the scene.
- **Playable sample.** 20 recordings per seed, fixed by hash. A recording counts as playable
  when a YouTube Music song search returns the same base title, a credited artist and a length
  within 15 s. The matcher is strict: one checked miss, *La bien paga* by Kutxi Romero, is
  credited to LosDelGas on YouTube Music. So 110 of 150 (73 %) is a lower bound.

**Identity.** MusicBrainz found every seed.
- Nach and Nirvana have three exact-name artists each. The best score picked the Spanish MC
  and the US band.
- The song titles of the YouTube Music page confirmed the choice for 6 of 8 seeds. Kase.O
  and Nirvana had no shared title, because a recording browse returns only 100 recordings in
  no useful order. Titles from the library are weak evidence this way.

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

**Release calendar.** MusicBrainz lacks most recent Spanish rap. Of the releases dated 2025 or
later on each YouTube Music artist page, MusicBrainz has no release group with the same title
for:

| Recycled J | Natos y Waor | Nach | Delaossa | Hard GZ | Kase.O | C. Tangana |
| --- | --- | --- | --- | --- | --- | --- |
| 10 of 12 | 10 of 11 | 8 of 10 | 8 of 10 | 9 of 11 | 2 of 4 | 0 of 1 |

Three were checked by hand with a release-group search: *MADRIZ*, *LACOSTA 2.5* and *Ruido*.

**Covers.** Cover Art Archive has a front cover for 33 of the 40 latest release groups.

**Photos.** 153 of 198 artists (seeds and proposed) have a Wikidata item and 138 have a photo.
Every photo found carries a free licence (CC BY, CC BY-SA, CC0 or public domain), almost all
requiring attribution. None of the five artists of the Hard GZ seed has one.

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
Checking playability takes one helper search per candidate, which gives about 1.4 requests per
playable candidate. Photos took 263 requests for 198 artists.

## Decision per capability

| Capability | Decision | Why, and what remains |
| --- | --- | --- |
| Artist identity | MusicBrainz | Found 8 of 8, homonyms included. It is unreliable from one address: nearly half its answers (37 of 77) were 503, and it had an outage. Cache 30 days, honour `Retry-After`, keep the library name when unavailable. Evaluate the ListenBrainz lookup with an installation token (#86 allows global credentials). |
| Similar artists | ListenBrainz labs, as a secondary signal | 7 of 8. It is a labs endpoint, without a stability promise, and not independent of LB Radio. |
| Radio candidates | LB Radio, medium mode, never alone | Coverage holds for 7 of 8 seeds. Affinity does not: clearly foreign artists appear for most Spanish rap seeds, and hard mode empties small artists. The engine must filter, using local listening, labs similarity and availability. It must cache the chosen batch, because the radio changes on every call. |
| Recording details | ListenBrainz metadata | 99 % known, with lengths and covers. |
| Playability | Helper search (YouTube Music) | 73 % of candidates is a lower bound. Check before queueing: a recording MBID is not something to play. |
| Release calendar | No free provider passes | MusicBrainz lacks 47 of 59 recent Spanish rap releases. YouTube Music gives only years. Deezer, used by 0.X, ends its anonymous access in January 2027. #54 must choose between year precision from the helper, or listing only what MusicBrainz knows. |
| Covers | Cover Art Archive, then the helper's thumbnails | 33 of 40. Slow tail (p95 9.7 s): a short timeout and the cache matter more than retries. |
| Artist photos | Wikidata and Commons, with attribution shown | 138 of 198 artists, all freely licensed. Wikidata answered 429 to 11 % of requests at a 100 ms gap: raise the gap before #51 relies on it. No photo, no fallback image. |

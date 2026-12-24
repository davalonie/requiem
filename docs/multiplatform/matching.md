# Recognising a song: ISRC and acoustic fingerprints

Study of [#93](https://github.com/davalonie/requiem/issues/93), measured on 23-12-2026. It asks how
many choices an import can save the person without taking a wrong recording, and whether ISRCs or
acoustic fingerprints help.

## Decision

- **The ISRC asked for decides between the files of the library** (in use). It is read from the tags
  Navidrome reports, without network or cost. A different ISRC says nothing.
- **Fingerprints are discarded**, on the server and through AcoustID or ShazamKit. Requiem computes
  none and sends none, so there is nothing to consent to or to turn off.
- **What stays in doubt is asked**, as before. Without network or provider an import still recognises
  the songs of the library and leaves the rest for the person.

## The rule

[`requiem-engine::matching`](../../crates/requiem-engine/src/matching.rs) chooses the only candidate
with the ISRC asked for when nothing speaks against it but the way its title or credits are written.
Its version, its length (within 3 s or 2 %) and an artist must agree: one ISRC may name several
recordings, so it is never enough alone. Two files with that ISRC are asked about.

- 0.X left out the identifiers of the library, and its matcher tied such a file at 100 with others of
  the same title, album and length.
- A title may carry an addition the file does not, such as «(From the film …)». When the song asked
  for has an ISRC and its title finds nothing, the library is searched once more without the
  addition.
- Songs from YouTube Music come without ISRC. Requiem does not write the one asked for in the file it
  downloads: that would make its own choice look verified.

## Metadata and ISRC

**Cases.** 400 songs of 16 artists, each as one release describes it. The candidates are the same
recording as another release describes it and up to four others with its title: live takes, remixes,
edits, clean and explicit versions, homonyms. Each case is asked again without the right candidate.
**The truth** is the recording MusicBrainz editors gave to each track, not anything Requiem says. The
artists were chosen before any result and go alternately to calibration and evaluation. The rule was
chosen with the first half; these are the numbers of the second.

| Evaluation half | Cases | No ISRC (0.X) | A different ISRC rules out | **Only the same one counts** |
| --- | --- | --- | --- | --- |
| Right one among namesakes: right | 144 | 58 | 58–88 | **81–88** |
| … wrong | | 11 | 1–2 | **1–2** |
| … asked | | 74 | 54–80 | **54–60** |
| Right one alone: right / asked | 48 | 37 / 11 | 27–40 / 8–21 | **39–40 / 8–9** |
| Only namesakes: wrong / rightly asked | 144 | 14 / 114 | 3 / 128 | **14 / 114** |

- **Ranges.** 179 of the 1,105 recordings have several ISRCs. The low end gives each file any of them;
  the high end, the one asked for when the recording has it.
- **Why a different ISRC says nothing.** It would avoid 11 of the 14 mistakes made when the right song
  is missing, but the import would not recognise up to 12 of 48 songs the library does have, and would
  download them again.
- **What is still taken wrongly**: 13 of those 14 are the clean version instead of the explicit one,
  with the same title and length. As in 0.X.
- **Unclear.** In up to 16 cases per row the matcher takes another recording that MusicBrainz does not
  tell apart: same title, artist, version and note. Most are one recording entered twice. They count
  neither as right nor as wrong.
- **Cost.** 37 µs per song in the median and 84 µs in the 95th percentile. No network and no
  noticeable memory.

**Bias.** These are the difficult cases on purpose, not the rate of a real import: 1,077 of the 1,455
recordings found in two releases share their title with another. 385 of the 1,105 recordings used have
no ISRC in MusicBrainz. Well-known artists are better described than the rest. The gain only reaches
files that carry an ISRC, which what Requiem downloads does not.

## Fingerprints

**Audio.** 32 families of songs that their authors published under Creative Commons in the Free Music
Archive: an original and the version its artist labels as clean, live, remix, acoustic, demo, edit,
instrumental or remaster. Each original was also re-encoded, cut, delayed, equalised, sped up by 4 %
and given four silenced words. Nothing came from Spotify, YouTube or a person's library.

Share of bits that differ between two [Chromaprint](https://github.com/acoustid/chromaprint)
fingerprints, at their best alignment:

| Compared with the original | Least | Median | Most |
| --- | --- | --- | --- |
| **Same**: re-encoded as AAC or MP3 | 0 % | 0.7 % | 2 % |
| **Same**: 3 s of silence added, or 5 s cut | 2 % | 4 % | 7 % |
| **Same**: louder and equalised | 4 % | 11 % | 17 % |
| Remaster, as published (3) | 3 % | 22 % | 48 % |
| **Other**: four words silenced | 0.5 % | 1 % | 3 % |
| **Other**: clean version, as published (6) | 0.1 % | 6 % | 42 % |
| **Other**: instrumental, as published (5) | 10 % | 15 % | 27 % |
| **Other**: edit or demo, as published (6) | 0.2 % | 40 % | 47 % |
| **Other**: live, remix, acoustic or sped up | 22 % | 43 % | 49 % |
| Another song | 44 % | 49 % | 52 % |

It recognises a performance very well, and does not see what the matcher gets wrong. A clean version is
closer to the original than an equalised copy. No limit separates them, not even one on the worst ten
seconds:

| Limit, from the calibration half | Copies recognised | Other versions taken for it |
| --- | --- | --- |
| The widest that takes nothing wrong | 5 of 65 | 0 of 77 |
| The narrowest that recognises every copy | 64 of 65 | 15 of 77, all clean versions |

And it would save an import no question:
- **There is nothing to compare with.** A fingerprint needs a file already known to be the song asked
  for. If the library has it, the import has finished with that song.
- **Every candidate would have to be downloaded**: 3.1 MB each, for songs that are then thrown away.
- **The image has no Chromaprint.** Its FFmpeg is built without it.
- Its own cost is small: 0.6 s per song (0.9 s in the 95th percentile), as much CPU, 54 MB of memory
  and 3 ms per comparison.

## External services

- **[AcoustID](https://acoustid.org/webservice)** names a fingerprint without a local reference. At its
  best it would settle 48 of the 102 cases that remain in doubt among namesakes. In 53, the right file
  shares its AcoustID with another candidate; in 1, AcoustID does not know it. It knows 1,010 of the
  1,105 recordings. It would still need every candidate downloaded, and it is free only for
  non-commercial use, at 3 requests per second and with a key per application. No fingerprint was sent:
  this comes from its public list of recordings.
- **[ShazamKit](https://developer.apple.com/shazamkit/android/)** has libraries for Apple systems and
  Android, not for a Linux server or a browser. Its catalogue asks for a token of an Apple developer
  account. It would recognise in the phone what the server has not downloaded yet, so it was not tried.
- **Spotify.** Its [policy](https://developer.spotify.com/personal/documentation/policy) allows moving
  the metadata of a person's own playlists and forbids analysing its content. Requiem uses its ISRC and
  text for that transfer, and never its audio or previews.

## Repeat it

```sh
# Metadata: a second, without network.
cargo run --release -p requiem-engine --example match_study -- tests/matching/corpus.json
# Audio: 460 MB from the FMA archive, then two minutes without network. It needs FFmpeg with Chromaprint.
.venv/bin/python tools/lab/match_audio.py fetch
.venv/bin/python tools/lab/match_audio.py run
```

[`corpus.json`](../../tests/matching/corpus.json) holds MusicBrainz core data (CC0), collected by
`tools/lab/match_corpus.py`. [`audio.json`](../../tests/matching/audio.json) holds the author, title,
licence, address and checksum of each song, not its audio.

**What would reopen it:** a source of candidates with ISRCs, or one that says which version is explicit
on both sides. The second is the mistake left.

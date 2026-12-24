# From 0.X to 1.0: converting an installation

[Plan](README.md) · [Storage](storage.md) · [Issue #90](https://github.com/davalonie/requiem/issues/90) · Data map [`tests/reference/DATA-MAP.md`](../../tests/reference/DATA-MAP.md)

`requiem-convert` turns the data folder of a stopped 0.X into a new 1.0 data folder. It is a
program apart from the server (`server/src/convert/`).

It copies the 0.X folder and never opens or changes it, so going back to 0.X only means
starting 0.X again. No music file, link, Navidrome playlist, star or rating is touched:
both versions use the same music folder and the same Navidrome.

In a Compose installation the stack runs it by itself the first time 1.0 starts. Follow
[From 0.X to 1.0](../installation.md#from-0x-to-10) there. This page is the detail.

## Steps

1. **Update to the last 0.X** and start it once, so its two databases are at their last version
   (`requiem.db` 1, `music.db` 6).
2. **Stop 0.X.** The program notices a 0.X that is still writing, and stops.
3. **Try it.** Nothing is left behind and nothing is activated:

   ```sh
   requiem-convert --from runtime --to runtime/1.0 --check
   ```

4. **Convert.** The same command without `--check`.
5. **Start 1.0** with `REQUIEM_DATA_DIR` on the new folder, and with the same `MUSIC_DIR`,
   `MUSIC_KEYS_DIR`, `MUSIC_SECRET_KEY_FILE` and OIDC settings as 0.X. An installation that manages
   its accounts still needs its `managed` marker. Everybody signs in again.

| Exit code | Meaning |
| --- | --- |
| 0 | Done, or checked |
| 1 | Stopped. The reason is printed and kept in `<to>/.converting/conversion.json` |
| 2 | Wrong arguments |
| 3 | Some rows need a decision (below). Nothing was activated |

After any stop, run the program again: it starts from the beginning and removes only what an
earlier run of its own left. The server refuses to start on a folder with a half-done conversion,
where it would create an empty installation.

It needs three times the size of the 0.X databases free, plus 32 MB, and checks it first.

## What is converted

| 0.X | 1.0 |
| --- | --- |
| Accounts, roles, disabled accounts and the library of each one | The same. An account whose Navidrome user was never created is left out, with a notice |
| Listening history | Every play with its id, times and both descriptions of the song. A phone that sends an old play again is recognised |
| Mixed playlists and covers | Same ids, order, repeated songs, revisions and images |
| Favourites, ratings, recent playlists and settings | The same |
| Downloads | The same, with files relative to the library. One that was running reads as interrupted, as when 0.X restarts |
| Playlist imports | Every position with its candidates and choices. One that was running is paused and can be resumed |
| Import batches and the manual inbox | The same, uploaded files included |
| OIDC links | The same. Each credential is opened to check it and kept as it was sealed |
| Receipts of saved files | Per library, so a song is not saved twice |
| Weekly list | Whether each person had it on |

Not converted: sessions, sign-in tickets, everything that only Aurral used, and what 1.0 builds
again (generated lists, the release calendar, matches, recommendations). The report counts the
rows of each table left out.

With an **external Navidrome**, 0.X kept no list of people. They come from its sessions, its OIDC
links and the Navidrome ids that own rows. Somebody without a session is named by their id
until they sign in, when Navidrome gives the name and libraries again.

## Rows that need a decision

A row is converted whole or kept aside with the reason. While one has no decision, nothing is
activated and the program lists them:

- **An unknown owner**: an id or name with no account, for example of somebody deleted.
  `--attach OWNER=WHO` gives the rows to an account, by Navidrome id or name (what that account
  already has wins). `--discard OWNER` leaves them out. Rows without any owner are `(none)`.
- **A row that cannot be read.** `--discard-invalid` leaves these out.

What is left out this way is not lost. The whole row stays in `migration_issues` for 90 days, and
the copy of the 0.X databases stays in `<to>/from-0.x`.

Other options: `--if-present` ends well, without doing anything, when there is no 0.X data or it is
already converted; `--leave TABLE` goes on although 0.X has a table this program does not know,
`--key FILE` names a key kept outside the folder, and `--forget-oidc` drops the OIDC links when
their key is lost.

## How it is proved

Before activating, the program reads both sides again. It compares every row of every account by
content, not only by count, reading 0.X's JSON apart from the code that converted it. Then it runs SQLite's
integrity check and the foreign key check. A difference stops it. The new `requiem.db` is moved into place as
the last step, so the folder is either whole or refused.

`tests/reference/test_conversion.py` runs each reference scenario on the real 0.X, stops it, converts
its folder and starts both versions: a restarted 0.X and a 1.0 must answer the same questions
for every person. All other comparisons with 0.X also start from converted data. The tests
in `server/src/convert/tests.rs` cover a missing or foreign key, a stop and a kill at each phase, a full disk, other
versions, a 0.X still writing, retries, unknown owners and unreadable rows.

## Files and keys

| In the new folder | Content |
| --- | --- |
| `requiem.db` | The converted facts. `cache.db` is created by the server |
| `credential.key` | A copy of 0.X's, unless it is kept elsewhere (`MUSIC_SECRET_KEY_FILE`) |
| `from-0.x/` | The copy of both 0.X databases, taken before converting. Delete it when 1.0 has your trust |
| `conversion.json` | The report |

All of them are readable only by their owner. **The key and the databases open the OIDC
credentials together**: keep them out of the web folder and in protected backups. `from-0.x/` holds the
0.X sessions too. Save a copy of the 0.X folder, of `runtime/keys` and `secrets/` and of the configuration
before starting; the music folder with its `.store` links needs its usual backup, since neither version
changes it here.

## Going back, and what is written afterwards

Stop 1.0 and start 0.X on its folder, which is as it was. **What people did in 1.0 meanwhile does
not go back**: plays, mixed playlists, favourites of external songs, settings and import history stay in
the 1.0 folder. What lives outside both databases does stay: music files saved by 1.0, and Navidrome's
playlists, stars and ratings.

If 0.X is used again and 1.0 is tried later, convert again into another empty folder. Two
conversions are not merged, so do not let people use both versions at once.

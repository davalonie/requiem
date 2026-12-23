# Recommendations

Requiem chooses the music it suggests on your own server, from your listening history. The history stays in Requiem,
separate for each account, and is never sent anywhere. The rules and their measurements are in
[Recommendation engine](multiplatform/recommendations.md).

## Listening history

A listen counts when you played at least half of the song or 4 minutes, whichever is less (songs shorter than 30 s
never count). The web and the app keep listens in a durable queue until Requiem saves them in that account's history,
also when the phone was offline when you listened. A listen sent twice counts once. Days, weeks and months of
«Historial y estadísticas» start at midnight in the device's time zone.

## A new account

Without listens there is nothing to start from, so Inicio offers a short, optional welcome: up to ten artists you
like, some genres and how much new music you want. What you listen to takes its place little by little. You can change
it later in **Personalizar Inicio**, where you also hide the lists you do not want.

## Seeds

Requiem takes your five most played artists of the last month (a shared credit counts for each performer) and finds
out who they are in MusicBrainz. Two artists with the same name are told apart by the songs you played; if that is not
enough, Requiem leaves the artist out instead of guessing. ListenBrainz then says which artists are similar.

What goes out is an artist's name or identifier. Users, counts, dates and lists never do.

## Generated playlists (Inicio → Hecho para ti)

| Playlist | Built from | Renewed |
| --- | --- | --- |
| **Mix diario** | What you played in the last year, your favourites, and new songs of the other lists. It asks no provider | Each day |
| **Requiem semanal** (you activate it) | Recordings of artists similar to your seeds | Each week, and with *Regenerar* |
| **Mix *Artist*** (one per seed) | Up to 3 songs by each of its 10 most similar artists | Each week |
| **Mix *genre*** (up to 3, or 5 if you chose them) | Your artists and similar ones of that genre | Each week |
| **Radar de novedades** | Songs of your artists' new releases | Every Friday |
| **En bucle**, **Vuelve a escuchar** | What you play most this month, and what you stopped playing 60 days ago | Each day |

Each list holds 30 songs by default (`MUSIC_GENERATED_PLAYLIST_SIZE`, 10–50). Every candidate is looked for in your
library first and in an administrator-permitted external source (YouTube) otherwise; candidates with neither are
left out. **Nothing is downloaded or written to Navidrome** (see [library.md](library.md)). A refresh never touches
a queue that is already playing, and a list you save as your own no longer changes.

## New releases

**Novedades para ti** shows what your most played artists, and artists similar to them, released in the last four
weeks or will release in the next four. Dates come from Apple's iTunes Search and MusicBrainz, for the country of
`MUSIC_STOREFRONT`. Reissues, and records that only the store knows and nothing else confirms, are left out.

## Radios

**Radio de la canción**, in the menu of any song, and **Radio del artista**, on an artist's page, start a queue of up
to 30 songs related to it. They come from your library, your artist mixes and, when the administrator allows it,
YouTube Music's own radio of that song or artist.

## Continue with similar music

When a queue ends, Requiem adds a small batch of 5 related songs and keeps playing. They follow the song that ended:
its artist, similar artists and the same kind of music. YouTube Music is asked only when what Requiem already has is not
enough. If nothing fits, the queue ends. It is on by default and can
be turned off in **Ajustes**.

## Not recommending something

**No recomendar**, in the menu of a song or on an artist's page, keeps that song or artist out of your lists, radios,
new releases and continuations. It is only for you, takes effect at once, and you can still search for it and play it.
**Ajustes → No recomendar** shows what you left out, with **Volver a recomendar**.

## Shuffle

**Ajustes → Reproducción** offers two kinds. *Clásico* puts every song in any order. *Inteligente* is random too, but
avoids playing the same artist or album twice in a row when the queue allows it.

## Without the internet, or without providers

With `MUSIC_EXTERNAL_PROVIDERS=off`, or for a person who turned them off in **Personalizar Inicio**, Requiem keeps the
lists that need only the history and the library: the daily mix, «En bucle» and «Vuelve a escuchar». When a provider
fails, the lists you had stay and Requiem tries again later.

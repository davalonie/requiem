# Library: when a song is saved into Navidrome

Navidrome only knows the files in its library folders. Requiem can also play songs that are not there (YouTube,
administrator-authorized HTTP sources), so it matters when a song becomes a real file in your library and when it
does not.

## A song is saved into your library when

| Action | What happens |
| --- | --- |
| **Importing a Spotify playlist** (link, Exportify CSV or ZIP) | Each song is first looked up in your library. Songs that are not there are searched on YouTube; when there are several plausible recordings the song waits in a review list for you to pick one. The chosen recording is downloaded (M4A) into your library folder, Navidrome rescans, and a Navidrome playlist is created with the songs found, in the original order |
| **Saving a YouTube song into a playlist or your favourites** (*Guardar en una playlist*) | A normal playlist can only hold library songs, so the recording is downloaded into your library first and then added. It says *Guardando…* meanwhile, and the menu can be closed |
| **Providing an MP3** (*Pendientes de añadir*) | Songs an import could not find wait in this list. For each one you can pick an MP3 you have the right to keep; it is stored in your library as MP3 192 kbit/s, and the original on your device is kept |
| **An administrator-authorized HTTP source** with the `persist` permission (`config/sources.json`) | Saved like a YouTube recording |

Every saved file is tagged with title, artists and album. With the metadata Compose file, when a YouTube Music
track only names itself as its album (or has none), Requiem asks Apple's public catalogue and uses an album edition
only when title, full credits and duration match a single candidate. The file is written to a temporary folder,
checked again and moved into the folder Navidrome assigns to your account. Requiem records each saved source, so
the same recording is not saved twice.

## A song is *not* saved when

- **You play it.** Listening to a YouTube song, however many times, never writes it into the library. There is no
  rule that saves a song after a number of listens.
- **It is in a mixed playlist** (*lista mixta*). Mixed playlists live in Requiem's own database and can hold library
  songs and external references side by side; the external ones stay external.
- **It is in a generated playlist** (the weekly list, the artist mixes). They are references resolved to your library
  first and to an authorized external source otherwise; nothing is downloaded. *Guardar una copia en tu biblioteca*
  makes an independent mixed playlist, still without downloading.
- **The phone keeps it.** The song cache, the Wi-Fi prefill and *Descargar en el teléfono* keep copies on the phone
  only; see [playback-and-cache.md](playback-and-cache.md).

## Shared playlists

**Compartir**, in the menu of a playlist, shows the people of the server by name; a tap shares it with one. It appears
in their playlists at once and there is nothing to accept. Everyone who has it can add, remove and reorder songs,
rename it, change its cover and share it with more people, and everyone sees each change (an open playlist looks for
them every ten seconds).

- **Its songs enter everyone's library.** Requiem links the stored copy, so nothing is downloaded again and the audio
  stays once on disk. Until Navidrome has read a new song, the playlist says it is on its way. External songs stay
  external.
- **A shared playlist is a mixed playlist.** Sharing a normal one turns it into a shared one, with its songs and its
  cover, and it leaves Navidrome's playlists. It holds at most 500 songs. It stays among the last ones played, and a
  copy kept on the device goes on under the new list. If an import made it, the songs you choose later go to the shared
  one, and what people changed there stays.
- **Everywhere.** The web, the computer app and the phone share from the playlist's menu, or from the open playlist;
  the player's **+** saves into shared playlists too. The car shows and plays them.
- **Salir de la lista** takes it away only from you; the others keep it, and it is deleted with the last person. The
  songs stay in your library.
- It needs an installation where Requiem manages the accounts (the main Compose file).

## YouTube permissions

YouTube is off until the administrator sets `MUSIC_YOUTUBE_CAPABILITIES` in `.env` to one or more of:

| Permission | Allows |
| --- | --- |
| `stream` | Playing YouTube songs without saving them |
| `offline` | Offline copies of YouTube songs on the phone |
| `persist` | Saving YouTube recordings into the library (imports, *Descargar y guardar*) |
| `cache` | The server keeps on its disk, for a week without use, the YouTube songs each person plays ([limits](playback-and-cache.md#server-caches)). Without it they stay in memory for a few minutes |

Download only content whose download the service allows and for which you hold the rights or permission.

## Reviewing a saved song's album

These two tools are not in the image. Run them from `middleware/` in a clone, with its Python environment active and
the music folder at hand:

```sh
python -m tools.review_recording_album "/mnt/musica/path/song.m4a" > plan.json
python -m tools.review_recording_album "/mnt/musica/path/song.m4a" --aplicar plan.json --copia "/backup/song.m4a"
```

The first command proposes an album edition with its evidence link; check it before applying. The second applies
exactly that proposal and keeps the whole original file at `--copia`. Rescan the library in Navidrome afterwards.
For albums split by collaborators in files imported before that fix, `python -m tools.repair_album_artists ROOT`
simulates the repair, `--aplicar --copia backup.json` writes it and `--restaurar backup.json` undoes it.

## Artists and their photos

**Biblioteca → Artistas** shows the main artists of your songs: whoever has an album or is the first performer of a
song. **Colaboradores** shows who only appears as a guest on somebody else's. The search looks at both.

An artist without a picture in Navidrome gets one by itself: from their page on YouTube Music or, failing that, a free
one from Wikimedia Commons. The first time in a large library takes a while, about 25 artists a minute, and the open
list fills in as they come. When it is not clear who an artist is, they keep the initial.

To put another one, open the artist and choose **Cambiar foto**: paste the link of their page on YouTube Music
(*Compartir* gives it) or pick an image of up to 8 MiB. Only you see it, it goes before any other, and an update does
not lose it. **Quitar la foto elegida** goes back to the automatic one.

## Removing songs

**Quitar de tu biblioteca** removes a song from your library and your playlists. For now it only removes songs nobody
else has saved; a shared song stays and Requiem says why. See [access.md](access.md#writing-and-removing-songs).

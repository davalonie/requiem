// Songs of YouTube Music in the rows of the app: as the queue takes them, from a search, an album or an artist.
import {tr} from './i18n.js';
import {toQueueTrack} from './homelab.js';

/** `around`: what the page the song is on knows and the song may not say (artist, album, cover). */
export function externalSong(row, around = {}) {
  const song = toQueueTrack({source: 'youtube', source_id: row.videoId, title: row.title || tr('search.untitled'),
    artist: row.channel || row.artist || around.artist || tr('search.unknown'), album: row.album || around.album || '',
    duration: row.duration || null}, row.thumbnail || around.thumbnail || null);
  return row.trackNumber ? {...song, track: row.trackNumber} : song;
}

/** Not a song of the library: no favourite, rating or file of its own there. */
export const isExternal = song => !!song?._musicTrack && song._musicTrack.source !== 'navidrome';

/** The same song: by id, or the same video under two ids. */
export function sameSong(a, b) {
  if (!a || !b) return false;
  const video = song => song._musicTrack?.source === 'youtube' ? song._musicTrack.source_id : null;
  return a.id === b.id || (video(a) !== null && video(a) === video(b));
}

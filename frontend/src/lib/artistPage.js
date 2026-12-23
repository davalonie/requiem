// What the artist list and the artist page share: the initial and its colour when there is no portrait, and the
// summary under the name.
import {tr} from './i18n.js';
const COLORS = ['#5b2dd6', '#8e5bd6', '#3f6fb5', '#2f8f83', '#b5527a', '#7a6a2f'];

export function artistColor(name = '') {
  let hash = 0;
  for (let i = 0; i < name.length; i++) hash = (Math.imul(31, hash) + name.charCodeAt(i)) | 0;
  return COLORS[(hash & 0x7fffffff) % COLORS.length];
}

export const artistInitial = name => ((name || '?').trim().charAt(0) || '?').toUpperCase();

export function artistSummary(songs, albums) {
  const parts = [];
  if (songs) parts.push(tr('common.songs', {count: songs}));
  if (albums) parts.push(tr('artistpage.albums', {count: albums}));
  return parts.join(' · ');
}

/** What a row says there is of an artist: albums, or songs for who only performs on the albums of others. */
export const artistCount = ({albumCount, songCount}) =>
  !albumCount && songCount ? tr('common.songs', {count: songCount}) : tr('common.albums', {count: albumCount || 0});

/** The same name written with other case or spacing. */
export const nameKey = name => String(name || '').normalize('NFKC').toLowerCase().split(/\s+/).filter(Boolean).join(' ');

/** Library artists (requiemArtists, the list Biblioteca shows) by name. Two artists with the same name are left
 * out: a name alone does not say which of them it is. */
export function artistDirectory(artists = []) {
  const map = new Map();
  for (const artist of artists) {
    const key = nameKey(artist?.name);
    if (key) map.set(key, map.has(key) ? null : artist);
  }
  return map;
}

/** The library artist a name stands for, or null when there is none or the name is shared. */
export const findArtist = (directory, name) => directory.get(nameKey(name)) || null;

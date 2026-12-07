// What the artist list and the artist page share: the initial and its colour when there is no portrait, and the
// summary under the name.
const COLORS = ['#5b2dd6', '#8e5bd6', '#3f6fb5', '#2f8f83', '#b5527a', '#7a6a2f'];

export function artistColor(name = '') {
  let hash = 0;
  for (let i = 0; i < name.length; i++) hash = (Math.imul(31, hash) + name.charCodeAt(i)) | 0;
  return COLORS[(hash & 0x7fffffff) % COLORS.length];
}

export const artistInitial = name => ((name || '?').trim().charAt(0) || '?').toUpperCase();

const count = (n, one, many) => `${n} ${n === 1 ? one : many}`;
export function artistSummary(songs, albums) {
  const parts = [];
  if (songs) parts.push(count(songs, 'cancion', 'canciones'));
  if (albums) parts.push(count(albums, 'album', 'albumes'));
  return parts.join(' · ');
}

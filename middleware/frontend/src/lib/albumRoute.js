// Addresses for Biblioteca → Álbumes in the web, after the # so reloading needs nothing from the server:
// #/biblioteca/albumes is the grid and #/biblioteca/albumes/<id> an open album.
export const ALBUM_GRID = '#/biblioteca/albumes';

export const albumHash = id => `${ALBUM_GRID}/${encodeURIComponent(id)}`;

/** {grid: true}, {album: id}, or null when the address is not one of these. */
export function parseAlbumRoute(hash) {
  if (hash === ALBUM_GRID || hash === `${ALBUM_GRID}/`) return {grid: true};
  if (!hash?.startsWith(`${ALBUM_GRID}/`)) return null;
  const raw = hash.slice(ALBUM_GRID.length + 1);
  if (raw.includes('/')) return null;
  try { return {album: decodeURIComponent(raw)}; } catch { return null; }
}

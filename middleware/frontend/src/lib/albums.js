// Album lists as in the app: the server names the album that collects loose songs («Singles», X-Requiem-Albums) and
// it is not shown as an album in Albumes or Inicio. Its songs stay in Canciones, playlists and search.
import {library} from './api.js';

export function withoutDefaultAlbum(page) {
  const albums = page?.album || [];
  return page?.defaultAlbum ? albums.filter(a => a.name !== page.defaultAlbum) : albums;
}

/** getAlbumList2 without the default album; one more is asked for so short rows keep their size. */
export async function albumList(params) {
  const size = Number(params.size) || 0;
  const r = await library('getAlbumList2', size ? {...params, size: size + 1} : params, {headers: {'X-Requiem-Albums': '1'}});
  const albums = withoutDefaultAlbum(r.albumList2);
  return size ? albums.slice(0, size) : albums;
}

export const ALBUM_PAGE = 500;

/** Every album, a page of 500 after another, without the default album. A page is full by what the server sent:
 *  a page of 500 that held the default album shows 499 and the next page is still asked for. */
export async function allAlbums(params, read = (query) => library('getAlbumList2', query, {headers: {'X-Requiem-Albums': '1'}})) {
  const albums = [];
  for (let offset = 0; ; offset += ALBUM_PAGE) {
    const page = (await read({...params, size: ALBUM_PAGE, offset})).albumList2;
    albums.push(...withoutDefaultAlbum(page));
    if ((page?.album || []).length < ALBUM_PAGE) return albums;
  }
}

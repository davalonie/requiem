import test from 'node:test';
import assert from 'node:assert/strict';
import {ALBUM_GRID, albumHash, parseAlbumRoute} from '../src/lib/albumRoute.js';

test('the grid and an open album have different addresses that read back', () => {
  assert.equal(ALBUM_GRID, '#/biblioteca/albumes');
  assert.deepEqual(parseAlbumRoute(ALBUM_GRID), {grid: true});
  assert.deepEqual(parseAlbumRoute(`${ALBUM_GRID}/`), {grid: true});
  for (const id of ['al-1', '0a1b2c3d4e', 'raro & 50%/x']) {
    if (id.includes('/')) { assert.equal(albumHash(id), `${ALBUM_GRID}/raro%20%26%2050%25%2Fx`); }
    assert.deepEqual(parseAlbumRoute(albumHash(id)), {album: id});
  }
});

test('other addresses are not album routes', () => {
  for (const hash of ['', '#', '#/inicio', '#/biblioteca', `${ALBUM_GRID}x`, `${ALBUM_GRID}/a/b`, `${ALBUM_GRID}/%E0%A4%A`, undefined]) {
    assert.equal(parseAlbumRoute(hash), null, String(hash));
  }
});

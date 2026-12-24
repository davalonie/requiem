import test from 'node:test';
import assert from 'node:assert/strict';
import {withoutDefaultAlbum, allAlbums} from '../src/lib/albums.js';

test('the album of loose songs named by the server is hidden', () => {
  const page = {defaultAlbum: 'Singles', album: [{name: 'Singles'}, {name: 'Mapa'}, {name: 'Singles (Live)'}]};
  assert.deepEqual(withoutDefaultAlbum(page).map(a => a.name), ['Mapa', 'Singles (Live)']);
});

test('without the server mark nothing is hidden, and an empty page is empty', () => {
  assert.deepEqual(withoutDefaultAlbum({album: [{name: 'Singles'}]}).map(a => a.name), ['Singles']);
  assert.deepEqual(withoutDefaultAlbum(undefined), []);
});

const shelf = (n, defaultAt = -1) => Array.from({length: n}, (_, i) => ({id: `al${i}`, name: i === defaultAt ? 'Singles' : `Disco ${String(i).padStart(3, '0')}`}));
const server = albums => {
  const calls = [];
  return {calls, read: async ({size, offset, type}) => {
    calls.push({size, offset, type});
    return {albumList2: {defaultAlbum: 'Singles', album: albums.slice(offset, offset + size)}};
  }};
};

test('650 albums: all of them, in order, the 501st and the last included, without the default album', async () => {
  const {calls, read} = server(shelf(650, 120));
  const albums = await allAlbums({type: 'alphabeticalByName'}, read);
  assert.equal(albums.length, 649);
  assert.equal(albums.some(a => a.name === 'Singles'), false);
  assert.ok(albums.find(a => a.id === 'al500')); assert.equal(albums.at(-1).id, 'al649');
  assert.deepEqual(albums.map(a => a.id), shelf(650).map(a => a.id).filter(id => id !== 'al120'));
  assert.deepEqual(calls.map(c => [c.offset, c.size, c.type]), [[0, 500, 'alphabeticalByName'], [500, 500, 'alphabeticalByName']]);
});

test('a full page that held the default album still asks for the next one', async () => {
  const {calls, read} = server(shelf(1000, 10));
  const albums = await allAlbums({type: 'alphabeticalByName'}, read);
  assert.equal(albums.length, 999);
  assert.deepEqual(calls.map(c => c.offset), [0, 500, 1000]);
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {artistCards, matchingPlaylists} from '../src/lib/searchResults.js';

const local = [{id: 'nd1', name: 'Hard GZ'}];
const external = [{channelId: 'yt1', name: 'Hard GZ'}];

test('the same artist in the library and in YouTube Music is one card, with the same song in both', () => {
  const cards = artistCards(local, external, [{title: 'Siembra', artist: 'Hard GZ'}], [{title: 'SIEMBRA', channel: 'Hard GZ'}]);
  assert.deepEqual(cards.map(c => [c.name, !!c.local, !!c.external]), [['Hard GZ', true, true]]);
});

test('an artist in only one source keeps its card', () => {
  assert.deepEqual(artistCards(local, [], [], []).map(c => [!!c.local, !!c.external]), [[true, false]]);
  assert.deepEqual(artistCards([], external, [], []).map(c => [!!c.local, !!c.external]), [[false, true]]);
});

test('the same name without a shared song, or two artists with that name, stays as separate cards', () => {
  assert.equal(artistCards(local, external, [{title: 'Siembra', artist: 'Hard GZ'}], [{title: 'Otra', channel: 'Hard GZ'}]).length, 2);
  const two = [...external, {channelId: 'yt2', name: 'Hard GZ'}];
  assert.equal(artistCards(local, two, [{title: 'Siembra', artist: 'Hard GZ'}], [{title: 'Siembra', channel: 'Hard GZ'}]).length, 3);
});

test('all twelve playlists that match are kept for the Playlists filter', () => {
  const rows = Array.from({length: 12}, (_, i) => ({name: `Entreno ${i + 1}`})).concat([{name: 'Cena'}]);
  assert.equal(matchingPlaylists(rows, 'entreno').length, 12);
  assert.equal(matchingPlaylists(rows, 'ENTRENO 1').length, 4);
});

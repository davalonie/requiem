import test from 'node:test';
import assert from 'node:assert/strict';
import {artistGroups, artistOrders, shownArtists} from '../src/lib/artistList.js';

const LIBRARY = [
  {name: 'Nube Gris', albumCount: 1, songCount: 9}, {name: 'Ágora', albumCount: 3, songCount: 4},
  {name: 'Mar', albumCount: 0, songCount: 5, guest: true}, {name: 'Margen', albumCount: 0, songCount: 1, guest: true}];
const names = options => shownArtists(LIBRARY, options).map(artist => artist.name);

test('the list shows the main artists first and tells how many of each there are', () => {
  assert.deepEqual(artistGroups(LIBRARY), {main: 2, guests: 2});
  assert.deepEqual(names(), ['Ágora', 'Nube Gris']);
  assert.deepEqual(names({group: 'guests'}), ['Mar', 'Margen']);
});

test('it goes by name, by songs or by albums', () => {
  assert.deepEqual(names({order: 'songs'}), ['Nube Gris', 'Ágora']);
  assert.deepEqual(names({order: 'albums'}), ['Ágora', 'Nube Gris']);
});

test('the order by albums is not offered to collaborators, who have none', () => {
  assert.deepEqual(artistOrders(shownArtists(LIBRARY)), ['name', 'songs', 'albums']);
  assert.deepEqual(artistOrders(shownArtists(LIBRARY, {group: 'guests'})), ['name', 'songs']);
  // It does not go away while a search finds nobody.
  assert.deepEqual(artistOrders([]), ['name', 'songs', 'albums']);
});

test('a search finds artists of both groups, whatever the accents', () => {
  assert.deepEqual(names({text: ' g'}), ['Ágora', 'Margen', 'Nube Gris']);
  assert.deepEqual(names({text: 'agora', group: 'guests'}), ['Ágora']);
});

test('with one group only, everybody is shown', () => {
  const guests = LIBRARY.filter(artist => artist.guest);
  assert.equal(shownArtists(guests).length, 2);
  // A server that does not tell them apart.
  assert.equal(shownArtists([{name: 'Eco'}], {group: 'guests'}).length, 1);
});

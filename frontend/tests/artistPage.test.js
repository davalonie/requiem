import test from 'node:test';
import assert from 'node:assert/strict';
import {artistColor, artistCount, artistInitial, artistSummary} from '../src/lib/artistPage.js';

test('the initial and its colour are stable for a name, also without a name', () => {
  assert.equal(artistInitial(' bruma clara'), 'B');
  assert.equal(artistInitial(''), '?');
  assert.equal(artistColor('Bruma Clara'), artistColor('Bruma Clara'));
});

test('the summary names what the library has: a collaborator with one song and no albums', () => {
  assert.equal(artistSummary(1, 0), '1 canción');
  assert.equal(artistSummary(7, 2), '7 canciones · 2 álbumes');
  assert.equal(artistSummary(0, 1), '1 álbum');
  assert.equal(artistCount({songCount: 1}), '1 canción');
  assert.equal(artistCount({albumCount: 2}), '2 álbumes');
  assert.equal(artistCount({albumCount: 0}), '0 álbumes');
});

test('names find their library artist, whatever the case or spacing, and homonyms find none', async () => {
  const {artistDirectory, findArtist} = await import('../src/lib/artistPage.js');
  const directory = artistDirectory([
    {id: '1', name: 'Bruma Clara', coverArt: 'ar-1'}, {id: '2', name: 'Faro Sur'},
    {id: '3', name: 'Eco'}, {id: '4', name: 'eco'}]);
  assert.equal(findArtist(directory, ' bruma  CLARA ').id, '1');
  assert.equal(findArtist(directory, 'Faro Sur').coverArt, undefined);
  assert.equal(findArtist(directory, 'Eco'), null);
  assert.equal(findArtist(directory, 'Nadie'), null);
});

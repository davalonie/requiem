import test from 'node:test';
import assert from 'node:assert/strict';
import {artistColor, artistInitial, artistSummary} from '../src/lib/artistPage.js';

test('the initial and its colour are stable for a name, also without a name', () => {
  assert.equal(artistInitial(' bruma clara'), 'B');
  assert.equal(artistInitial(''), '?');
  assert.equal(artistColor('Bruma Clara'), artistColor('Bruma Clara'));
});

test('the summary names what the library has: a collaborator with one song and no albums', () => {
  assert.equal(artistSummary(1, 0), '1 cancion');
  assert.equal(artistSummary(7, 2), '7 canciones · 2 albumes');
  assert.equal(artistSummary(0, 1), '1 album');
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {get} from 'svelte/store';

const kept = new Map();
globalThis.localStorage = {getItem: k => kept.get(k) ?? null, setItem: (k, v) => kept.set(k, v), removeItem: k => kept.delete(k)};
const {isBlocked, radioQueue, sameArtist} = await import('../src/lib/recommend.js');
const {keepShuffleMode, shuffleMode} = await import('../src/lib/shuffleMode.js');

test('an artist is the same whatever the accents, case and spaces, and nobody is not an artist', () => {
  assert.ok(sameArtist('Rosalía', ' rosalia '));
  assert.ok(sameArtist('Natos  y Waor', 'natos y waor'));
  assert.ok(!sameArtist('Natos', 'Natos y Waor'));
  assert.ok(!sameArtist('', ''));
  assert.ok(isBlocked({artists: ['Rosalía'], tracks: []}, 'ROSALIA'));
  assert.ok(!isBlocked(null, 'Rosalía'), 'nothing is known yet');
});

test('a radio plays its song first and says where every song comes from', () => {
  const items = [{id: '1', cover: null, track: {source: 'navidrome', source_id: 'n1', title: 'Brisa', artist: 'Sal'}},
    {id: '2', cover: 'https://img.example/a.jpg', track: {source: 'youtube', source_id: 'aaaaaaaaaaa', title: 'Ola', artist: 'Mar'}}];
  const queue = radioQueue(items, 'Marea', {id: 'n0', title: 'Marea'});
  assert.deepEqual(queue.map(s => s.id), ['n0', 'n1', 'youtube|aaaaaaaaaaa']);
  assert.ok(queue.every(s => s._from === 'Radio de Marea'));
  assert.deepEqual(radioQueue(items, 'Mar').map(s => s.id), ['n1', 'youtube|aaaaaaaaaaa'], 'the one of an artist has no first song');
});

test('the shuffle type is kept on the device and an unknown one is the classic', () => {
  assert.equal(get(shuffleMode), 'classic');
  keepShuffleMode('smart');
  assert.equal(get(shuffleMode), 'smart');
  assert.equal(kept.get('requiem:shuffle-mode'), 'smart');
  keepShuffleMode('whatever');
  assert.equal(get(shuffleMode), 'classic');
});

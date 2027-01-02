import test from 'node:test';
import assert from 'node:assert/strict';
import {clockText, cost, mostlyGone, sizeText, timeText, wanted} from '../src/lib/recover.js';
import {choose} from '../src/lib/i18n.js';

const songs = [{id: 'a', bytes: 4e6}, {id: 'b', bytes: 5e6, earlier: true}, {id: 'c', bytes: 6e6, left: true}, {id: 'd', bytes: 7e6}];

test('what the person perhaps removed, or did not want before, is not chosen for them', () => {
  assert.deepEqual([...wanted(songs)], ['a', 'd']);
});

test('the cost is that of the chosen ones, at the pace the server says', () => {
  assert.deepEqual(cost(songs, new Set(['a', 'd']), 24), {count: 2, bytes: 11e6, minutes: 1});
  assert.deepEqual(cost(songs, new Set(), 24), {count: 0, bytes: 0, minutes: 0});
});

test('Biblioteca says it only when most of the songs are gone, and nobody is at it', () => {
  const state = {allowed: true, state: 'idle', missing: 6, total: 10};
  assert.equal(mostlyGone(state), true);
  for (const other of [{missing: 5}, {allowed: false}, {state: 'running', missing: null}, {state: 'paused'}]) assert.equal(mostlyGone({...state, ...other}), false);
  assert.equal(mostlyGone({...state, missing: 0, total: 0}), false);
});

test('times and sizes as people say them, in both languages', () => {
  choose('es');
  assert.equal(timeText(0), '1 minuto más o menos');
  assert.equal(timeText(40), 'unos 40 minutos');
  assert.equal(timeText(95), 'unas 1,5 horas');
  assert.equal(timeText(61), 'alrededor de 1 hora');
  assert.equal(sizeText(3e5), '1 MB');
  assert.equal(sizeText(12.34e9), '12,3 GB');
  choose('en');
  assert.equal(timeText(1200), 'about 20 hours');
  assert.equal(sizeText(480e6), '480 MB');
  assert.match(clockText(1800000000), /^\d\d:\d\d$/);
  choose('system');
});

// The music kept on the computer: what the page tells its player of it.
import test from 'node:test';
import assert from 'node:assert/strict';
import { get } from 'svelte/store';
import { createKept, size } from '../src/platform/desktop/kept.js';

function setup() {
  const orders = [], heard = {};
  let now = {rows: [], songs: {}, bytes: 0, problem: null};
  const kept = createKept(async (order, data) => { orders.push([order, data]); return order === 'downloads_state' ? now : order === 'server_answers' ? true : undefined; },
    async (name, fn) => { heard[name] = fn; });
  return {kept, orders, wait: () => new Promise(r => setTimeout(r, 5)),
    change(next) { now = {...now, ...next}; heard.downloads({}); }, server: up => heard.server({payload: up})};
}

test('with the server away the player has only the songs that are whole', async () => {
  const s = setup(), told = [];
  await s.wait();
  s.kept.follow((online, ready) => told.push([online, ready]));
  s.change({songs: {a: 'done', b: 'pending'}});
  await s.wait();
  assert.deepEqual(told, [[true, []]]); // With it, what is kept changes nothing.
  s.server(false);
  s.change({songs: {a: 'done', b: 'done', c: 'failed'}});
  await s.wait();
  s.server(true);
  assert.deepEqual(told.slice(1), [[false, ['a']], [false, ['a', 'b']], [true, []]]);
});

test('a song is kept without the marks of the queue it was in', async () => {
  const s = setup();
  await s.kept.keep({kind: 'album', id: '1', title: 'A', songs: [{id: 'x', coverArt: 'c', _playlist: {id: 'p'}, _from: 'P'}]});
  const {chosen} = s.orders.find(o => o[0] === 'downloads_keep')[1];
  assert.deepEqual(chosen.songs, [{id: 'x', coverArt: 'c'}]);
  assert.equal(chosen.coverArt, 'c');
});

test('only a kept list follows the one of the server', async () => {
  const s = setup();
  await s.wait();
  s.kept.seen('playlist:1', []);
  assert.ok(!s.orders.some(o => o[0] === 'downloads_follow'));
  s.change({rows: [{key: 'playlist:1'}]});
  await s.wait();
  s.kept.seen('playlist:1', []);
  assert.ok(s.orders.some(o => o[0] === 'downloads_follow'));
});

test('bytes are read as a person reads them', () => {
  assert.deepEqual([0, 950, 12_400_000, 3_250_000_000].map(n => size(n, 'es-ES')), ['0 B', '950 B', '12 MB', '3,3 GB']);
});

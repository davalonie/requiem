import test from 'node:test';
import assert from 'node:assert/strict';
import {get} from 'svelte/store';
import {uuid} from '../src/lib/uuid.js';
import {createSaveQueue, Final, Later} from '../src/lib/saveQueue.js';

const song = {id: 's1', title: 'Marea'}, video = {id: 'preview|v1', title: 'Brisa', video: 'v1'};
/** A server with playlists, and a device whose clock only moves when told. */
function world({storage = new Map()} = {}) {
  const w = {who: 'ana', storage, online: true, copies: new Map(), sent: [], lists: new Map([['p1', {name: 'Mareas', songs: []}], ['p2', {name: 'Otra', songs: []}]]),
    refuse: {}, lose: 0, failed: [], settled: [], created: [], jobs: 0, job: 'done', time: 0, timers: [], gate: null};
  const reach = async () => { if (w.gate) await w.gate; if (!w.online) throw new Later(true); };
  const answer = () => { if (w.lose > 0) { w.lose--; throw new Later(true); } };     // Done, but nobody hears of it.
  w.open = () => createSaveQueue({
    storage: {getItem: k => storage.get(k) ?? null, setItem: (k, v) => { if (w.full) throw new Error('full'); storage.set(k, v); }, removeItem: k => storage.delete(k)},
    account: () => w.who, now: () => w.time,
    setTimer: (f, ms) => { const timer = {f, at: w.time + ms}; w.timers.push(timer); return timer; },
    clearTimer: timer => { w.timers = w.timers.filter(t => t !== timer); },
    local: track => track.video ? w.copies.get(track.video) || null : track.id,
    put: async (list, id, track, on) => {
      await reach();
      w.sent.push([w.who, list, id, on]);
      if (w.refuse[list]) throw w.refuse[list];
      const songs = w.lists.get(list).songs, at = songs.indexOf(id);
      if (on && at < 0) songs.push(id); else if (!on && at >= 0) songs.splice(at, 1);
      answer();
    },
    fetch: async (track, job, keep) => {
      await reach();
      if (!job) { w.jobs++; keep('job-' + w.jobs); }
      if (w.job === 'error') throw new Final('save.downloadFailed', true);
      if (w.job !== 'done') throw new Later(false, 1.5);
      w.copies.set(track.video, 'copy-' + track.video);
    },
    lists: async () => { await reach(); return [...w.lists].map(([id, l]) => ({id, name: l.name, songCount: l.songs.length})); },
    create: async name => { await reach(); const id = `made-${w.lists.size}`; w.lists.set(id, {name, songs: []}); answer(); return w.silent ? null : id; },
    settled: (key, list, on) => w.settled.push([key, list, on]), created: (id, real) => w.created.push(real), failed: f => w.failed.push(f),
  });
  w.pass = async (queue, seconds) => {
    const until = w.time + seconds * 1000;
    for (;;) {
      await queue.idle();
      const due = w.timers.filter(t => t.at <= until).sort((a, b) => a.at - b.at)[0];
      if (!due) break;
      w.timers = w.timers.filter(t => t !== due); w.time = Math.max(w.time, due.at); due.f();
    }
    w.time = until;
  };
  w.songs = list => w.lists.get(list).songs;
  w.queue = w.open(); w.queue.start();
  return w;
}
const row = (w, key, list) => get(w.queue).songs[key]?.[list];

test('a UUID is one also without HTTPS', () => {
  const form = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/, real = crypto.randomUUID;
  Object.defineProperty(crypto, 'randomUUID', {value: undefined, configurable: true});
  const made = Array.from({length: 50}, uuid);
  Object.defineProperty(crypto, 'randomUUID', {value: real, configurable: true});
  assert.ok([...made, uuid()].every(id => form.test(id))); assert.equal(new Set(made).size, 50);
});

test('a tick is there at once, is sent behind and leaves nothing waiting', async () => {
  const w = world();
  let open; w.gate = new Promise(r => { open = r; });
  w.queue.want('s1', song, 'p1', true, {base: false});
  assert.equal(row(w, 's1', 'p1').on, true);
  assert.equal(row(w, 's1', 'p1').phase, 'sending', 'a quick one says nothing');
  w.time = 800; w.queue.refresh();
  assert.equal(row(w, 's1', 'p1').phase, 'slow');
  open(); await w.queue.idle();
  assert.deepEqual(w.songs('p1'), ['s1']);
  assert.deepEqual(w.settled, [['s1', 'p1', true]]);
  assert.equal(row(w, 's1', 'p1'), undefined);
  assert.equal(w.storage.size, 0);
});

test('without a connection it waits on the device, also after closing and opening', async () => {
  const w = world(); w.online = false;
  w.queue.want('s1', song, 'p1', true, {base: false});
  w.queue.want('s1', song, 'p2', true, {base: true});
  await w.queue.idle();
  assert.deepEqual(row(w, 's1', 'p1'), {on: true, base: false, phase: 'offline'});
  const later = world({storage: w.storage});
  assert.equal(row(later, 's1', 'p1').on, true);
  await later.queue.idle();
  assert.deepEqual(later.songs('p1'), ['s1']);
  assert.equal(later.storage.size, 0);
});

test('an answer that is lost does not put the song twice', async () => {
  const w = world(); w.lose = 2;
  w.queue.want('s1', song, 'p1', true, {base: false});
  await w.pass(w.queue, 60);
  assert.equal(w.sent.length, 3);
  assert.deepEqual(w.songs('p1'), ['s1']);
});

test('it is tried again with more and more time in between, and at once when the connection is back', async () => {
  const w = world(); w.online = false;
  const at = []; const real = w.queue;
  w.queue.want('s1', song, 'p1', true, {base: false});
  for (const expected of [2, 5, 10, 30]) {
    await real.idle();
    const next = w.timers.filter(t => t.at > w.time && t.at - w.time >= 1000)[0];
    at.push((next.at - w.time) / 1000); assert.equal(at.at(-1), expected);
    await w.pass(real, expected);
  }
  w.online = true; real.kick(); await real.idle();
  assert.deepEqual(w.songs('p1'), ['s1']);
  assert.equal(w.timers.filter(t => t.at - w.time >= 1000).length, 0, 'no try is left behind');
});

test('changing your mind before it leaves sends nothing; after, the last word wins', async () => {
  const w = world(); w.online = false;
  const q = w.queue;
  q.want('s1', song, 'p1', true, {base: false}); q.want('s1', song, 'p1', false);
  await q.idle();
  // The first one may have reached the server, so «must not be» has to be said too.
  w.online = true; q.kick(); await q.idle();
  assert.deepEqual(w.songs('p1'), []);
  const calm = world(); calm.who = ''; calm.queue.start(); calm.who = 'ana';
  let open; calm.gate = new Promise(r => { open = r; });
  calm.queue.want('s1', song, 'p1', true, {base: false});
  await new Promise(r => setTimeout(r, 0));
  calm.queue.want('s1', song, 'p1', false); calm.queue.want('s1', song, 'p1', true); calm.queue.want('s1', song, 'p1', false);
  open(); await calm.queue.idle();
  assert.deepEqual(calm.sent.map(s => s[3]), [true, false]);
  assert.deepEqual(calm.songs('p1'), []);
});

test('what cannot be takes the tick off, says why, and does not stop the others', async () => {
  const w = world(); w.refuse.p1 = new Final('save.listGone');
  w.queue.want('s1', song, 'p1', true, {base: false, listName: 'Mareas'});
  w.queue.want('s1', song, 'p2', true, {base: false});
  await w.queue.idle();
  assert.deepEqual(row(w, 's1', 'p1'), {on: false, phase: 'failed', reason: 'save.listGone', retry: false});
  assert.deepEqual(w.songs('p2'), ['s1']);
  assert.equal(w.failed.length, 1); assert.equal(w.failed[0].lists[0].name, 'Mareas');
  assert.equal(w.storage.size, 0, 'it is not sent again');
});

test('a list the server cannot change now does not hold back the others', async () => {
  const w = world(); w.refuse.p1 = new Later();
  w.queue.want('s1', song, 'p1', true, {base: false}); w.queue.want('s1', song, 'p2', true, {base: false});
  await w.queue.idle();
  assert.deepEqual(w.songs('p2'), ['s1']);
  assert.equal(row(w, 's1', 'p1').phase, 'later');
  delete w.refuse.p1; await w.pass(w.queue, 3);
  assert.deepEqual(w.songs('p1'), ['s1']);
});

test('a song that has to be downloaded says so, is asked for once, and goes to every list', async () => {
  const w = world(); w.job = 'downloading';
  w.queue.want('v', video, 'p1', true, {base: false});
  assert.equal(row(w, 'v', 'p1').phase, 'slow');
  await w.queue.idle();
  w.queue.want('v', video, 'p2', true, {base: false});
  await w.pass(w.queue, 4);
  assert.equal(row(w, 'v', 'p1').phase, 'slow', 'looking again is not a failure');
  // Closed and opened meanwhile, it follows the same download.
  const later = world({storage: w.storage}); await later.queue.idle();
  assert.equal(later.jobs, 0);
  assert.deepEqual([later.songs('p1'), later.songs('p2')], [['copy-v1'], ['copy-v1']]);
  assert.equal(w.jobs, 1);
});

test('a download that fails takes every tick off in one notice, and can be tried again', async () => {
  const w = world(); w.job = 'error';
  w.queue.want('v', video, 'p1', true, {base: false}); w.queue.want('v', video, 'p2', true, {base: false});
  await w.queue.idle();
  assert.equal(w.failed.length, 1); assert.equal(w.failed[0].lists.length, 2); assert.equal(w.failed[0].retry, true);
  assert.equal(row(w, 'v', 'p1').reason, 'save.downloadFailed');
  w.job = 'done'; w.queue.retry('v', 'p1'); await w.queue.idle();
  assert.deepEqual([w.songs('p1'), w.songs('p2')], [['copy-v1'], []]);
  assert.equal(w.jobs, 2);
});

test('a new playlist whose answer is lost is made once, with the song in it', async () => {
  for (const how of ['lose', 'silent']) {
    const w = world(); w[how] = how === 'lose' ? 1 : true;
    w.lists.set('old', {name: 'Verano', songs: []});       // Another one with that name, from before.
    const id = w.queue.make('Verano');
    w.queue.want('s1', song, id, true, {base: false, listName: 'Verano'});
    assert.equal(row(w, 's1', id).on, true);
    await w.pass(w.queue, 30);
    const named = [...w.lists].filter(([, l]) => l.name === 'Verano');
    assert.equal(named.length, 2, how);
    assert.deepEqual(named.map(([, l]) => l.songs), [[], ['s1']]);
    assert.equal(w.storage.size, 0);
  }
});

test('two new ones with the same name are two, and one left without songs is made too', async () => {
  const w = world(); w.silent = true;
  const a = w.queue.make('Verano'), b = w.queue.make('Verano');
  w.queue.want('s1', song, a, true, {base: false}); w.queue.want('s2', {...song, id: 's2'}, b, true, {base: false});
  await w.pass(w.queue, 60);
  assert.deepEqual([...w.lists.values()].filter(l => l.name === 'Verano').map(l => l.songs.length), [1, 1]);
  const offline = world(); offline.online = false; offline.queue.make('Sola');
  await offline.queue.idle(); offline.online = true; offline.queue.kick(); await offline.queue.idle();
  assert.equal([...offline.lists.values()].filter(l => l.name === 'Sola').length, 1);
});

test('each account has its own, and one never sends what another left', async () => {
  const w = world(); w.online = false;
  w.queue.want('s1', song, 'p1', true, {base: false}); await w.queue.idle();
  w.online = true; w.who = 'bea'; w.queue.start();
  await w.pass(w.queue, 600);
  assert.deepEqual(get(w.queue).songs, {}); assert.deepEqual(w.sent, []);
  w.queue.want('s2', {...song, id: 's2'}, 'p2', true, {base: false}); await w.queue.idle();
  w.who = 'ana'; w.queue.start(); await w.queue.idle();
  assert.deepEqual(w.sent, [['bea', 'p2', 's2', true], ['ana', 'p1', 's1', true]]);
});

test('without room on the device it still saves while it is open, and damage is ignored', async () => {
  const w = world(); w.full = true; w.online = false;
  w.queue.want('s1', song, 'p1', true, {base: false}); await w.queue.idle();
  assert.equal(row(w, 's1', 'p1').on, true);
  w.online = true; w.queue.kick(); await w.queue.idle();
  assert.deepEqual(w.songs('p1'), ['s1']);
  const broken = world({storage: new Map([['requiem:por-guardar:ana', '{oops']])});
  assert.deepEqual(get(broken.queue).songs, {});
});

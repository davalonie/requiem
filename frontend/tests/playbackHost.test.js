import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { loadCore } from '../src/lib/playback/core.js';
import { createPlaybackHost } from '../src/lib/playback/host.js';

const Session = await loadCore(readFileSync(new URL('../src/lib/playback/pkg/requiem_wasm_bg.wasm', import.meta.url)));
const song = (id, artist = 'A') => ({id, title: id.toUpperCase(), artist, album: `${artist} album`, duration: 200, coverArt: id});
const yt = id => ({id: `youtube|${id}`, title: id, artist: 'Y', _previewUrl: `/api/preview/${id}`,
  _musicTrack: {source: 'youtube', source_id: id, title: id, artist: 'Y', album: '', duration: 180}});

function memory() {
  const data = new Map();
  return {data, getItem: k => data.get(k) ?? null, setItem: (k, v) => data.set(k, String(v)), removeItem: k => data.delete(k)};
}

function lab({storage = memory(), account = 'acct-1', suggest = async () => []} = {}) {
  const loads = [], calls = [], timers = [];
  let clock = 1000, last = null;
  const engine = {
    load: a => { loads.push(a); last = a; },
    preview: a => { calls.push(['preview', a.loadId, a.track.id]); last = a; },
    play: id => calls.push(['play', id]), pause: id => calls.push(['pause', id]),
    seek: (id, ms) => calls.push(['seek', id, ms]), stop: () => calls.push(['stop']),
  };
  const host = createPlaybackHost({Session, account, engine, suggest, storage, seed: 59, now: () => clock,
    schedule: (fn, ms) => { timers.push(fn); return timers.length; }, unschedule: () => {}});
  return {host, loads, calls, storage, timers, get last() { return last; }, advance(ms) { clock += ms; },
    // The engine confirms the current load.
    playing(ms = 0) { host.player({type: 'playing', loadId: last.loadId, positionMs: ms}); },
    ended() { host.player({type: 'ended', loadId: last.loadId}); }};
}

const titles = v => v.order.map(i => v.queue[i].id);

test('a queue plays through Core and the interface sees list, current and play order', () => {
  const l = lab();
  l.host.replace([song('a'), song('b'), song('c')], 1);
  assert.equal(l.loads.length, 1);
  assert.equal(l.loads[0].track.id, 'b');
  assert.equal(l.loads[0].track.coverArt, 'b', 'the interface keeps its own details of each song');
  let v = l.host.view();
  assert.deepEqual([v.queue.map(t => t.id), v.currentIndex, v.loading], [['a', 'b', 'c'], 1, true]);
  l.playing();
  v = l.host.view();
  assert.deepEqual([v.playing, v.loading], [true, false]);
  l.ended();
  assert.equal(l.loads.at(-1).track.id, 'c');
  assert.equal(l.host.view().currentIndex, 2);
});

test('a late ended of the previous song does not advance twice', () => {
  const l = lab();
  l.host.replace([song('a'), song('b'), song('c')], 0);
  l.playing();
  const old = l.last.loadId;
  l.host.command('next', {expectedCurrent: l.host.snapshot.current}, 'mediaButton');
  l.host.player({type: 'ended', loadId: old});
  assert.deepEqual(l.loads.map(a => a.track.id), ['a', 'b']);
  // The same press arriving twice from the headset: the second finds the song already left.
  const out = l.host.command('next', {expectedCurrent: l.loads[0].entryId}, 'mediaButton');
  assert.equal(out.ack.result, 'alreadySatisfied');
});

test('hand-picked songs stay first when shuffle starts, and Play next can be undone', () => {
  const l = lab();
  l.host.replace([song('a'), song('b1', 'B'), song('b2', 'B')], 0);
  l.playing();
  l.host.command('enqueue', {tracks: [l.host.known(song('x'))]});
  l.host.command('enqueue', {tracks: [l.host.known(song('y'))]});
  l.host.command('setShuffle', {mode: 'classic'});
  const v = l.host.view();
  assert.deepEqual(titles(v).slice(0, 3), ['a', 'x', 'y']);
  assert.deepEqual(titles(v).slice(3).sort(), ['b1', 'b2']);
  const {added} = l.host.command('playNext', {tracks: [l.host.known(song('z'))]});
  assert.deepEqual(titles(l.host.view()).slice(0, 2), ['a', 'z']);
  l.host.command('undoQueued', {entryId: added[0]});
  assert.ok(!l.host.view().queue.some(t => t.id === 'z'));
});

test('the session survives a reload paused at the same song and second, per account', () => {
  const storage = memory();
  const first = lab({storage});
  first.host.replace([song('a'), song('b')], 1);
  first.playing(0);
  first.host.player({type: 'progress', loadId: first.last.loadId, positionMs: 42000});
  first.host.close();
  const again = lab({storage});
  const v = again.host.view();
  assert.deepEqual([v.queue.map(t => t.id), v.currentIndex, v.positionMs, v.playing], [['a', 'b'], 1, 42000, false]);
  assert.equal(v.queue[1].coverArt, 'b', 'details of each song were kept with the queue');
  assert.equal(again.loads.length, 0, 'restoring never starts audio');
  again.host.command('play');
  assert.deepEqual([again.loads[0].track.id, again.loads[0].positionMs, again.loads[0].play], ['b', 42000, true]);
  // Another account on the same browser starts with its own (empty) session.
  assert.equal(lab({storage, account: 'acct-2'}).host.view().queue.length, 0);
});

test('a damaged saved session starts empty instead of half restored', () => {
  const storage = memory();
  storage.setItem('music:playback:acct-1', JSON.stringify({core: {schema: 99}, tracks: {}}));
  const l = lab({storage});
  assert.equal(l.host.view().queue.length, 0);
  assert.equal(storage.getItem('music:playback:acct-1'), null);
});

test('a one-song queue asks for suggestions and plays the first after Next at second zero', async () => {
  let asked = null, answer;
  const l = lab({suggest: (request, known) => { asked = {request, known}; return new Promise(r => { answer = r; }); }});
  l.host.replace([song('a')], 0);
  assert.equal(asked.request.seeds[0].id, 'a');
  assert.deepEqual(asked.known.queued, ['navidrome:a']);
  assert.equal(asked.known.last.id, 'a', 'with the whole song that ends, for the server to look for what fits');
  l.playing();
  l.host.command('next');
  assert.equal(l.loads.length, 1, 'waits for the batch instead of stopping');
  answer([yt('v1aaaaaaaaa'), yt('v2aaaaaaaaa')]);
  await new Promise(r => setTimeout(r, 0));
  assert.equal(l.loads.at(-1).track.id, 'youtube|v1aaaaaaaaa');
  const v = l.host.view();
  assert.ok(v.queue[1]._auto, 'suggestions are marked as such');
  assert.deepEqual(v.automatic, ['youtube|v1aaaaaaaaa', 'youtube|v2aaaaaaaaa']);
});

test('an answer for a replaced queue is discarded', async () => {
  let answer;
  const l = lab({suggest: () => new Promise(r => { answer = r; })});
  l.host.replace([song('a')], 0);
  const late = answer;
  l.host.replace([song('b'), song('c'), song('d')], 0);
  late([yt('v1aaaaaaaaa')]);
  await new Promise(r => setTimeout(r, 0));
  const v = l.host.view();
  assert.deepEqual(v.queue.map(t => t.id), ['b', 'c', 'd']);
  assert.equal(l.host.snapshot.continuation.discardedBatches, 1);
});

test('five quick skips are reported once, with where they landed', () => {
  const skips = [];
  const storage = memory();
  const loads = [];
  let clock = 0, last;
  const timers = [];
  const host = createPlaybackHost({Session, account: 'acct-1', storage, seed: 1, now: () => clock,
    engine: {load: a => { loads.push(a); last = a; }, preview() {}, play() {}, pause() {}, seek() {}, stop() {}},
    suggest: async () => [], onSkips: s => skips.push(s.map(e => e.track.id)),
    schedule: fn => { timers.push(fn); return timers.length; }, unschedule: () => {}});
  host.replace(['a', 'b', 'c', 'd', 'e', 'f', 'g'].map(id => song(id)), 0);
  host.player({type: 'playing', loadId: last.loadId, positionMs: 0});
  for (let i = 0; i < 5; i++) { clock += 200; host.command('next'); }
  clock += 2000;
  timers.at(-1)();
  assert.deepEqual(skips, [['a', 'b', 'c', 'd', 'e']]);
  assert.equal(loads.at(-1).track.id, 'f');
});

test('a preview leaves the queue alone and returns to the same second', () => {
  const l = lab();
  l.host.replace([song('a'), song('b')], 0);
  l.playing();
  l.host.player({type: 'progress', loadId: l.last.loadId, positionMs: 30000});
  l.host.command('preview', {track: l.host.known(yt('pppppppppp1')), resumeAfter: true});
  let v = l.host.view();
  assert.equal(v.preview.track.id, 'youtube|pppppppppp1');
  assert.equal(v.preview.status, 'loading');
  l.host.setPreviewStatus('paused'); // The browser keeps a finished preview on screen until Back.
  assert.equal(l.host.view().preview.status, 'paused');
  l.host.command('endPreview');
  v = l.host.view();
  assert.equal(v.preview, null);
  assert.deepEqual([l.loads.at(-1).track.id, l.loads.at(-1).positionMs, l.loads.at(-1).play], ['a', 30000, true]);
});

test('a full browser storage keeps playing and says so through the host', () => {
  const storage = memory();
  storage.setItem = () => { throw new Error('QuotaExceededError'); };
  let problems = 0;
  const loads = [];
  const host = createPlaybackHost({Session, account: 'acct-1', storage, seed: 3, now: () => 1,
    engine: {load: a => loads.push(a), preview() {}, play() {}, pause() {}, seek() {}, stop() {}},
    suggest: async () => [], onStorageError: () => problems++, schedule: fn => { fn(); return 1; }, unschedule: () => {}});
  host.replace([song('a'), song('b')], 0);
  host.player({type: 'playing', loadId: loads[0].loadId, positionMs: 0});
  host.player({type: 'ended', loadId: loads[0].loadId});
  assert.equal(loads.at(-1).track.id, 'b');
  assert.ok(problems >= 1);
});

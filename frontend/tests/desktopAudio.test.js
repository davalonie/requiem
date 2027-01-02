// The audio element of the computer app: the order in which a page's player hears things.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createDesktopAudio } from '../src/platform/desktop/audio.js';
import { desktopKeys, sendable } from '../src/platform/desktop/app.js';

const NAMES = ['play', 'playing', 'pause', 'waiting', 'loadedmetadata', 'seeked', 'ended', 'error'];
function setup() {
  const orders = [], heard = [];
  let tell, clock = 0, refuse = null;
  const audio = createDesktopAudio(async (order, data) => { if (refuse === order) throw new Error('no'); orders.push([order, data]); }, fn => { tell = fn; },
    {now: () => clock});
  for (const name of NAMES) audio.addEventListener(name, () => heard.push(name));
  const loadNow = () => orders.findLast(o => o[0] === 'audio_load')[1].load;
  return {audio, orders, heard, pass: ms => { clock += ms; }, refuse: order => { refuse = order; },
    tell: (type, more = {}) => tell({type, load: loadNow(), ...more}), wait: () => new Promise(r => setTimeout(r, 5))};
}

test('a song starts at the second chosen when it opened', async () => {
  const s = setup();
  s.audio.addEventListener('loadedmetadata', () => { s.audio.currentTime = 30; }, {once: true});
  s.audio.src = '/api/stream/a';
  await s.audio.play();
  await s.wait();
  assert.equal(s.audio.paused, false);
  s.tell('ready', {duration: 200});
  await s.wait();
  assert.deepEqual(s.orders.map(o => o[0]), ['audio_stop', 'audio_load', 'audio_seek', 'audio_play']);
  assert.equal(s.audio.duration, 200);
  s.pass(500);
  assert.equal(s.audio.currentTime, 30, 'the clock waits for the sound');
  s.tell('positioned', {position: 30});
  s.pass(500);
  assert.equal(s.audio.currentTime, 30.5);
  assert.deepEqual(s.heard, ['play', 'loadedmetadata', 'seeked', 'playing']);
});

test('what is told of a song that is gone is not heard', async () => {
  const s = setup();
  s.audio.src = '/api/stream/a';
  await s.wait();
  const old = s.orders.at(-1)[1].load;
  s.audio.src = '/api/stream/b';
  await s.wait();
  s.tell('ended', {load: old});
  assert.equal(s.audio.ended, false);
  assert.deepEqual(s.heard, []);
});

test('pausing keeps the second, and an old report does not move it', async () => {
  const s = setup();
  s.audio.src = '/api/stream/a';
  await s.audio.play();
  await s.wait();
  s.tell('ready', {duration: 100}); s.tell('positioned', {position: 0});
  s.pass(2000);
  s.audio.pause();
  s.pass(5000);
  s.tell('tick', {position: 2.2});
  assert.equal(s.audio.currentTime, 2);
  await s.wait();
  assert.equal(s.heard.at(-1), 'pause');
});

test('the end, a failure and a song the app refuses', async () => {
  const s = setup();
  s.audio.src = '/api/stream/a';
  await s.audio.play();
  await s.wait();
  s.tell('ready', {duration: 100});
  s.tell('ended');
  assert.deepEqual(s.heard.slice(-2), ['pause', 'ended']);
  assert.equal(s.audio.currentTime, 100);
  s.audio.src = '/api/stream/b';
  assert.equal(s.audio.ended, false);
  await s.wait();
  s.tell('failed', {code: 2});
  assert.equal(s.audio.error.code, 2);
  s.refuse('audio_load');
  s.audio.src = '/api/stream/c';
  assert.equal(s.audio.error, null);
  await s.wait();
  assert.equal(s.audio.error.code, 4);
});

test('the keys do not get in the way of typing', () => {
  const done = [];
  const keys = desktopKeys({mac: false, toggle: () => done.push('toggle'), next: () => done.push('next'), prev: () => done.push('prev'), search: () => done.push('search'), quit: () => done.push('quit')});
  const press = (key, {ctrlKey = false, inside = []} = {}) => keys({key, ctrlKey, preventDefault() {}, target: {closest: list => list.split(', ').some(x => inside.includes(x)) || null}});
  press(' '); press(' ', {inside: ['input']}); press(' ', {inside: ['button']});
  press('ArrowRight', {ctrlKey: true}); press('ArrowRight', {ctrlKey: true, inside: ['input']}); press('ArrowRight');
  press('f', {ctrlKey: true, inside: ['input']}); press('q', {ctrlKey: true});
  assert.deepEqual(done, ['toggle', 'next', 'search', 'quit']);
});

test('a Mac has them with Command', () => {
  const done = [];
  const keys = desktopKeys({mac: true, next: () => done.push('next'), search: () => done.push('search')});
  const press = (key, held) => keys({key, ...held, preventDefault() {}, target: {closest: () => null}});
  press('ArrowRight', {ctrlKey: true}); press('f', {ctrlKey: true}); // Those move between its desktops, or through a text.
  press('ArrowRight', {metaKey: true}); press('f', {metaKey: true});
  assert.deepEqual(done, ['next', 'search']);
});

test('a file is sent as its bytes, and the rest as it is', async () => {
  const sent = await sendable(new File(['cover'], 'cover.png', {type: 'image/png'}));
  assert.ok(sent instanceof ArrayBuffer);
  assert.equal(new TextDecoder().decode(sent), 'cover');
  assert.equal(await sendable('{"a":1}'), '{"a":1}');
  assert.equal(await sendable(undefined), undefined);
});

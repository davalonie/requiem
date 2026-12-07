import test from 'node:test';
import assert from 'node:assert/strict';
import {get} from 'svelte/store';
import {parseVolume, setLevel, toggleMute, shownLevel, volumeIcon, volume, bindVolume, VOLUME_KEY} from '../src/lib/volume.js';

test('the slider sets the level and gives the sound back; the speaker mutes and restores the level', () => {
  let state = parseVolume(null);
  assert.deepEqual(state, {level: 1, muted: false, last: 1});
  state = setLevel(state, 0.25);
  assert.equal(shownLevel(state), 25);
  state = toggleMute(state);
  assert.equal(state.muted, true); assert.equal(shownLevel(state), 0); assert.equal(volumeIcon(state), 'ph-speaker-x');
  state = toggleMute(state);
  assert.deepEqual(state, {level: 0.25, muted: false, last: 0.25});
  assert.equal(volumeIcon(state), 'ph-speaker-low');
  state = toggleMute(state); state = setLevel(state, 0.8);
  assert.deepEqual(state, {level: 0.8, muted: false, last: 0.8});
  assert.equal(volumeIcon(state), 'ph-speaker-high');
});

test('down to 0 with the slider, the speaker brings back the last audible level', () => {
  let state = setLevel(setLevel(parseVolume(null), 0.4), 0);
  assert.equal(volumeIcon(state), 'ph-speaker-x');
  state = toggleMute(state);
  assert.deepEqual(state, {level: 0.4, muted: false, last: 0.4});
});

test('levels stay within 0 and 100 %, and a broken saved value is the default', () => {
  assert.equal(setLevel(parseVolume(null), 7).level, 1);
  assert.equal(setLevel(parseVolume(null), -1).level, 0);
  assert.equal(setLevel({level: 0.3, muted: false, last: 0.3}, 'x').level, 0.3);
  assert.deepEqual(parseVolume('{roto'), {level: 1, muted: false, last: 1});
  assert.deepEqual(parseVolume('{"level":"x"}'), {level: 1, muted: false, last: 1});
  assert.deepEqual(parseVolume('{"level":0.3,"muted":true,"last":0.3}'), {level: 0.3, muted: true, last: 0.3});
});

test('the player gets the saved level on start and every change is kept for the next visit', () => {
  const values = new Map([[VOLUME_KEY, '{"level":0.25,"muted":true,"last":0.25}']]);
  const storage = {getItem: k => values.get(k) ?? null, setItem: (k, v) => values.set(k, v)};
  const audio = {volume: 1, muted: false};
  const stop = bindVolume(audio, storage);
  assert.equal(audio.volume, 0.25); assert.equal(audio.muted, true);
  volume.update(toggleMute);
  assert.equal(audio.muted, false);
  volume.update(s => setLevel(s, 0.6));
  assert.equal(audio.volume, 0.6);
  assert.deepEqual(JSON.parse(values.get(VOLUME_KEY)), get(volume));
  stop();
  const broken = {getItem() { throw new Error('blocked'); }, setItem() { throw new Error('blocked'); }};
  const other = {volume: 0.5, muted: true};
  bindVolume(other, broken)();
  assert.equal(other.volume, 1); assert.equal(other.muted, false);
});

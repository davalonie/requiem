import test from 'node:test';
import assert from 'node:assert/strict';
import {downloadState, songMark} from '../src/lib/phoneDownload.js';

const row = more => ({key: 'playlist:1', done: 0, total: 3, failed: 0, running: false, waiting: null, ...more});
const state = more => downloadState(row(more)).state;

test('a download is only done when every song is whole', () => {
  assert.equal(downloadState(undefined).state, 'none');
  assert.equal(state({running: true}), 'running');
  assert.equal(state({running: true, done: 2, failed: 1}), 'running');
  assert.equal(state({done: 2, failed: 1}), 'failed');
  assert.equal(state({done: 2}), 'failed');
  assert.equal(state({done: 3}), 'done');
});

test('it says what it waits for and how many are missing', () => {
  assert.deepEqual([downloadState(row({running: true, waiting: 'wifi'})).key, state({running: true, waiting: 'wifi'})], ['offline.waitWifi', 'waiting']);
  assert.equal(downloadState(row({running: true, waiting: 'network'})).key, 'offline.waitNetwork');
  assert.equal(downloadState(row({done: 1, failed: 2, noRoom: true})).key, 'offline.noRoom');
  assert.equal(downloadState(row({done: 1, failed: 2})).values.count, 2);
});

test('the mark of a song follows its own copy', () => {
  assert.equal(songMark(undefined), null);
  assert.equal(songMark('IN_COLLECTION').key, 'tracks.onPhone');
  assert.equal(songMark('COLLECTION_DOWNLOADING').key, 'tracks.downloadingNow');
  assert.equal(songMark('COLLECTION_FAILED').key, songMark('FAILED').key);
});

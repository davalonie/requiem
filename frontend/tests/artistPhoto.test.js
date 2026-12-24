import test from 'node:test';
import assert from 'node:assert/strict';
import {awaitPhoto, photoCredit} from '../src/lib/artistPhoto.js';

const settle = () => new Promise(done => setTimeout(done, 40));

test('a photo names its author and licence, or where it comes from', () => {
  const youtube = {source: 'YouTube Music', author: null, license: null, page: 'https://music.youtube.com/channel/UC1'};
  assert.equal(photoCredit(youtube), 'YouTube Music');
  assert.equal(photoCredit({...youtube, page: null}), '');
  assert.equal(photoCredit({author: 'Ada Luz', license: 'CC BY-SA 4.0', page: 'https://commons.wikimedia.org/x'}), 'Ada Luz · CC BY-SA 4.0');
  assert.equal(photoCredit({author: null, license: 'Public domain', page: 'https://x'}), 'Public domain');
  assert.equal(photoCredit(undefined), '');
});

test('a page asks while its photo is being looked for, and stops when it is found, given up or closed', async () => {
  const answers = [{pending: true}, {pending: true, coverArt: 'requiem-photo-1', credit: {}}, {pending: true}];
  const asked = [], found = [];
  const ask = async (verb, params) => { asked.push([verb, params.key]); return {photo: answers[asked.length - 1]}; };
  awaitPhoto('abc', p => found.push(p.coverArt), ask, [1, 1, 1, 1]);
  await settle();
  assert.deepEqual([asked.length, asked[0], found], [2, ['requiemArtistPhoto', 'abc'], ['requiem-photo-1']]);
  let count = 0;
  awaitPhoto('abc', () => assert.fail('nothing was found'), async () => { count++; return {photo: {pending: false}}; }, [1, 1, 1]);
  awaitPhoto('abc', () => assert.fail('no answer'), async () => { count++; throw new Error('offline'); }, [1, 1, 1]);
  awaitPhoto('', () => assert.fail('nothing to look for'), async () => { count += 100; }, [1]);
  const stop = awaitPhoto('abc', () => assert.fail('closed'), async () => { count += 100; }, [5]);
  stop();
  await settle();
  assert.equal(count, 2);
});

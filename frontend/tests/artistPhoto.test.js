import test from 'node:test';
import assert from 'node:assert/strict';
import {awaitPhoto, followPhotos, photoCredit, photoProblem} from '../src/lib/artistPhoto.js';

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

test('an open list asks for what is new until nothing is being looked for, but not while it is hidden', async () => {
  const answers = [{mark: 20, pending: true, found: {}}, null, {mark: 30, pending: true, found: {a: 'requiem-photo-1'}},
    {mark: 40, pending: false, found: {b: 'requiem-photo-2'}}];
  const asked = [], found = [];
  let hidden = 2;
  const ask = async (verb, {since}) => {
    asked.push(since);
    const photos = answers[asked.length - 1];
    if (!photos) throw new Error('offline');
    return {photos};
  };
  followPhotos(10, news => found.push(news), ask, [1], () => hidden-- > 0);
  await settle();
  assert.deepEqual(asked, [10, 20, 20, 30]);
  assert.deepEqual(found, [{a: 'requiem-photo-1'}, {b: 'requiem-photo-2'}]);
  let count = 0;
  const down = async () => { count++; throw new Error('offline'); };
  followPhotos(10, () => assert.fail('nothing was found'), down, [1], () => false);
  followPhotos(undefined, () => assert.fail('nothing is looked for'), down, [1], () => false);
  followPhotos(10, () => assert.fail('closed'), down, [5], () => false)();
  await settle();
  assert.equal(count, 5, 'it gives up when nobody answers');
});

test('a photo that is not taken says why', () => {
  const said = detail => photoProblem({detail, message: 'x'});
  assert.match(said('not the address of an artist on YouTube Music'), /music\.youtube\.com\/channel/);
  assert.match(said('that page is not of an artist with a photo'), /no es de un artista/);
  assert.match(said('image exceeds 8 MiB'), /8 MiB/);
  assert.match(said('image exceeds 24 megapixels'), /24 megap/);
  assert.match(said('YouTube Music did not answer'), /no responde/);
  assert.equal(said(undefined), 'x');
  assert.equal(photoProblem({detail: [{msg: 'x'}], message: 'y'}), 'y');
});

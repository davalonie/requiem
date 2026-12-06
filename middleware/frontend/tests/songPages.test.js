import test from 'node:test';
import assert from 'node:assert/strict';
import {readPages, appendUnique} from '../src/lib/songPages.js';

const library = n => Array.from({length: n}, (_, i) => ({id: `s${i}`}));
const server = (songs, {fail = {}} = {}) => {
  const calls = [];
  const fetchPage = async (offset, size) => {
    calls.push(offset);
    if (fail[offset]) { fail[offset]--; throw new Error('503'); }
    return songs.slice(offset, offset + size);
  };
  return {calls, fetchPage};
};

test('10 000 songs: the first page is handed over before the second is asked for, 21 requests in all', async () => {
  const {calls, fetchPage} = server(library(10000));
  let list = [], requestsAtFirstPage = null;
  const result = await readPages(fetchPage, {onPage: batch => { list = appendUnique(list, batch); requestsAtFirstPage ??= calls.length; }});
  assert.deepEqual(result, {done: true});
  assert.equal(requestsAtFirstPage, 1);
  assert.equal(calls.length, 21);
  assert.equal(list.length, 10000);
  assert.equal(list.at(-1).id, 's9999');
});

test('a later page that fails keeps what arrived and resumes from it without repeating songs', async () => {
  const {calls, fetchPage} = server(library(1200), {fail: {500: 1}});
  let list = [];
  const onPage = batch => { list = appendUnique(list, batch); };
  const first = await readPages(fetchPage, {onPage});
  assert.equal(first.offset, 500); assert.equal(first.error.message, '503');
  assert.equal(list.length, 500);
  const again = await readPages(fetchPage, {from: first.offset, onPage});
  assert.deepEqual(again, {done: true});
  assert.equal(list.length, 1200);
  assert.equal(new Set(list.map(s => s.id)).size, 1200);
  assert.deepEqual(calls, [0, 500, 500, 1000]);
});

test('a newer reading cancels the old one, which hands over nothing more', async () => {
  const {fetchPage} = server(library(1500));
  let live = true, pages = 0;
  const result = await readPages(fetchPage, {alive: () => live, onPage: () => { pages++; live = false; }});
  assert.deepEqual(result, {cancelled: true});
  assert.equal(pages, 1);
});

test('songs repeated across pages are added once', () => {
  const list = appendUnique([{id: 'a'}, {id: 'b'}], [{id: 'b'}, {id: 'c'}, {id: 'c'}]);
  assert.deepEqual(list.map(s => s.id), ['a', 'b', 'c']);
  const same = [{id: 'a'}];
  assert.equal(appendUnique(same, [{id: 'a'}]), same);
});

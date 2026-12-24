import test from 'node:test';
import assert from 'node:assert/strict';
import { pageScroll } from '../src/lib/pageScroll.js';

test('a page opens at its top and going back finds each one where it was', async () => {
  const view = {scrollTop: 0};
  const open = pageScroll(() => view);
  await open(0);
  view.scrollTop = 640;          // results
  await open(1);
  assert.equal(view.scrollTop, 0);
  view.scrollTop = 200;          // an artist
  await open(2);
  assert.equal(view.scrollTop, 0);
  view.scrollTop = 90;           // an album
  await open(1);
  assert.equal(view.scrollTop, 200);
  await open(1);                 // the same page changed: it stays
  assert.equal(view.scrollTop, 200);
  await open(0);
  assert.equal(view.scrollTop, 640);
});

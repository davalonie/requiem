// «Are you sure?» of the page (lib/ask.js).
import test from 'node:test';
import assert from 'node:assert/strict';
import { get } from 'svelte/store';
import { question, sure } from '../src/lib/ask.js';

test('it answers what the person presses', async () => {
  const yes = sure('Delete it?', 'Delete');
  assert.deepEqual([get(question).text, get(question).yes], ['Delete it?', 'Delete']);
  get(question).answer(true);
  assert.equal(await yes, true);
});

test('another question answers no to the one before', async () => {
  const first = sure('One?', 'Yes'), second = sure('Two?', 'Yes');
  assert.equal(await first, false);
  get(question).answer(true);
  assert.equal(await second, true);
});

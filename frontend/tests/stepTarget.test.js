import test from 'node:test';
import assert from 'node:assert/strict';
import {webStepIndex} from '../src/lib/stepTarget.js';

test('a swipe lands where next and previous would: in order, at the ends and with repeat all', () => {
  const base = {index: 1, length: 3};
  assert.equal(webStepIndex(base, 1), 2);
  assert.equal(webStepIndex(base, -1), 0);
  assert.equal(webStepIndex({...base, index: 2}, 1), -1);
  assert.equal(webStepIndex({...base, index: 2, repeat: 'all'}, 1), 0);
  assert.equal(webStepIndex({...base, index: 0}, -1), -1);
  assert.equal(webStepIndex({index: 0, length: 1}, 1), -1);
});

test('with shuffle the song shown is the next one of the shuffle order, not of the queue', () => {
  const shuffled = {index: 4, length: 5, shuffle: true, shuffled: [2, 4, 0, 3, 1], shufflePos: 1};
  assert.equal(webStepIndex(shuffled, 1), 0);
  assert.equal(webStepIndex(shuffled, -1), 2);
  assert.equal(webStepIndex({...shuffled, index: 1, shufflePos: 4}, 1), -1);
  assert.equal(webStepIndex({...shuffled, index: 1, shufflePos: 4, repeat: 'all'}, 1), 2);
});

test('after 3 seconds Previous starts the song again, so no other song comes in', () => {
  assert.equal(webStepIndex({index: 1, length: 3, elapsed: 12}, -1), -1);
  assert.equal(webStepIndex({index: 1, length: 3, elapsed: 12}, 1), 2);
});

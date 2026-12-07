import test from 'node:test';
import assert from 'node:assert/strict';
import {seekTarget, seekValueText, seekKeydown} from '../src/lib/seekKeys.js';

test('arrows move 5 s, pages 10 %, Home and End the ends', () => {
  assert.equal(seekTarget('ArrowRight', 60, 200), 65);
  assert.equal(seekTarget('ArrowUp', 60, 200), 65);
  assert.equal(seekTarget('ArrowLeft', 60, 200), 55);
  assert.equal(seekTarget('ArrowDown', 60, 200), 55);
  assert.equal(seekTarget('PageUp', 60, 200), 80);
  assert.equal(seekTarget('PageDown', 60, 200), 40);
  assert.equal(seekTarget('Home', 60, 200), 0);
  assert.equal(seekTarget('End', 60, 200), 200);
});

test('jumps stay within the start and the end', () => {
  assert.equal(seekTarget('ArrowLeft', 2, 200), 0);
  assert.equal(seekTarget('PageDown', 10, 200), 0);
  assert.equal(seekTarget('ArrowRight', 198, 200), 200);
  assert.equal(seekTarget('PageUp', 195, 200), 200);
});

test('no duration or another key: nothing to do', () => {
  assert.equal(seekTarget('ArrowRight', 0, 0), null);
  assert.equal(seekTarget('ArrowRight', 0, NaN), null);
  assert.equal(seekTarget('Enter', 10, 200), null);
  assert.equal(seekTarget('Tab', 10, 200), null);
});

test('the value a screen reader hears', () => {
  assert.equal(seekValueText(65, 220), '1:05 de 3:40');
  assert.equal(seekValueText(0, 0), '0:00 de 0:00');
});

test('keydown seeks by fraction and stops the page scroll; Tab and shortcuts pass through', () => {
  const calls = [];
  const key = (k, extra = {}) => {
    let prevented = false;
    seekKeydown({key: k, preventDefault: () => { prevented = true; }, ...extra}, {currentTime: 50, duration: 100}, f => calls.push(f));
    return prevented;
  };
  assert.equal(key('ArrowRight'), true);
  assert.equal(key('Home'), true);
  assert.equal(key('Tab'), false);
  assert.equal(key('ArrowLeft', {altKey: true}), false);
  assert.deepEqual(calls, [0.55, 0]);
});

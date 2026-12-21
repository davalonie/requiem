// The shared playback examples (tests/contracts, #61, #63) replayed through the very module the
// browser loads: the web decides queue and order exactly as the native tests of Requiem Core.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { loadCore } from '../src/lib/playback/core.js';
import { CONTRACT_VERSION } from '../src/lib/playback/tracks.js';

const Session = await loadCore(readFileSync(new URL('../src/lib/playback/pkg/requiem_wasm_bg.wasm', import.meta.url)));
const dir = new URL('../../tests/contracts/playback/', import.meta.url);
const files = readdirSync(dir).filter(name => name.endsWith('.json'));

test('every shared example is here', () => assert.ok(files.length >= 8, files.join()));

for (const name of files) {
  test(`contract example ${name}`, () => {
    const doc = JSON.parse(readFileSync(new URL(name, dir), 'utf8'));
    assert.equal(doc.contractVersion, CONTRACT_VERSION);
    let core = new Session(JSON.stringify(doc.config));
    try {
      for (const [i, step] of doc.steps.entries()) {
        if (step.restart) {
          const restored = Session.restore(core.save());
          core.free();
          core = restored;
          assert.deepEqual(JSON.parse(core.snapshot()), step.expectSnapshot, `restart ${i}`);
        } else {
          assert.deepEqual(JSON.parse(core.handle(JSON.stringify(step.input))), step.expect, `step ${i}`);
        }
      }
      assert.deepEqual(JSON.parse(core.snapshot()), doc.finalSnapshot);
    } finally {
      core.free();
    }
  });
}

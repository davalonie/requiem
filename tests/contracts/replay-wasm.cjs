// Run the same offline examples against wasm-bindgen's Node target.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { WasmSession, contractVersion } = require(path.resolve(process.argv[2]));
const dir = path.join(__dirname, 'playback');
const files = fs.readdirSync(dir).filter(name => name.endsWith('.json'));
assert.ok(files.length);
for (const name of files) {
  const doc = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
  assert.equal(contractVersion(), doc.contractVersion);
  let core = new WasmSession(JSON.stringify(doc.config));
  try {
    for (const [i, step] of doc.steps.entries()) {
      if (step.restart) {
        const saved = core.save();
        const restored = WasmSession.restore(saved);
        core.free();
        core = restored;
        assert.deepEqual(JSON.parse(core.snapshot()), step.expectSnapshot, name + ' restart ' + i);
      } else {
        const actual = JSON.parse(core.handle(JSON.stringify(step.input)));
        assert.deepEqual(actual, step.expect, name + ' step ' + i);
      }
    }
    assert.deepEqual(JSON.parse(core.snapshot()), doc.finalSnapshot, name);
  } finally {
    core.free();
  }
}
console.log(files.length + ' playback examples passed in WebAssembly');

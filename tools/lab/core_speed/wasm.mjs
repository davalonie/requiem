// How long Core takes with the shared examples in the very module the browser loads (#92). See run.sh.
import { readFileSync, readdirSync } from 'node:fs';
import { loadCore } from '../../../frontend/src/lib/playback/core.js';

const [dir, count] = process.argv.slice(2);
const rounds = Number(count ?? 300);
const Session = await loadCore(readFileSync(new URL('../../../frontend/src/lib/playback/pkg/requiem_wasm_bg.wasm', import.meta.url)));
const examples = readdirSync(dir).filter(name => name.endsWith('.json')).map(name => {
  const doc = JSON.parse(readFileSync(`${dir}/${name}`, 'utf8'));
  // null: the example saves the session and opens it again here.
  return {config: JSON.stringify(doc.config), steps: doc.steps.map(step => step.restart ? null : JSON.stringify(step.input))};
});
const inputs = examples.reduce((n, e) => n + e.steps.length, 0);
const round = () => {
  for (const {config, steps} of examples) {
    let core = new Session(config);
    for (const step of steps) {
      if (step !== null) { core.handle(step); continue; }
      const next = Session.restore(core.save());
      core.free();
      core = next;
    }
    core.free();
  }
};
for (let i = 0; i < rounds / 10; i++) round();
const times = Array.from({length: rounds}, () => {
  const start = performance.now();
  round();
  return (performance.now() - start) * 1000 / inputs;
}).sort((a, b) => a - b);
console.log(`${examples.length} examples, ${inputs} steps: ${times[rounds >> 1].toFixed(1)} us per step (median), ${times[Math.floor(rounds * .95)].toFixed(1)} (95 %)`);

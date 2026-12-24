// Draws the real components without a browser, for the tests that look at what a screen shows.
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createServer } from 'vite';

globalThis.localStorage ??= {getItem: () => null, setItem() {}, removeItem() {}, clear() {}, key: () => null, length: 0};
// What the components ask a browser for while they are drawn.
globalThis.requestAnimationFrame ??= () => 0;
globalThis.cancelAnimationFrame ??= () => {};
globalThis.RequiemPage = {state: () => '{"signedIn":true,"forget":false}'};

/** Loads modules of `src` as built for `mode` ('android' for the phone). Each caller has a cache of its own: test files run at once. */
export async function modules(t, mode) {
  const cacheDir = mkdtempSync(join(tmpdir(), 'requiem-drawing-'));
  const vite = await createServer({mode, cacheDir, appType: 'custom', logLevel: 'error', optimizeDeps: {noDiscovery: true},
    server: {middlewareMode: true, hmr: false, ws: false, watch: null}});
  t.after(async () => { await vite.close(); rmSync(cacheDir, {recursive: true, force: true}); });
  return path => vite.ssrLoadModule(path);
}

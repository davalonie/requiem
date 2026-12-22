// Requiem Core in the browser (#68), loaded once. A failed load is tried again at the next press.
import init, { WasmCopies, WasmSession, contractVersion } from './pkg/requiem_wasm.js';
import { CONTRACT_VERSION } from './tracks.js';

let ready = null;

/** `module`: the WebAssembly bytes (Node tests); the browser fetches the file built next to this one. */
export function loadCore(module) {
  ready ??= init(module === undefined ? undefined : {module_or_path: module}).then(() => {
    if (contractVersion() !== CONTRACT_VERSION) throw new Error(`contract ${contractVersion()}`);
    return WasmSession;
  });
  ready.catch(() => { ready = null; });
  return ready;
}

/** Core's chooser of copies; call it once loadCore has finished. */
export const newCopies = () => new WasmCopies();

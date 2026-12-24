// The Android build and the installed app play natively: the browser module is not bundled there. It exports the
// names of the real one, or the build fails.
export default function init() { return Promise.reject(new Error('Requiem Core is native here')); }
export class WasmSession {}
export class WasmCopies {}
export const contractVersion = () => 0;

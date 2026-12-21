// The Android build plays through its native player: the browser module is not bundled there.
export default function init() { return Promise.reject(new Error('Requiem Core is native here')); }
export class WasmSession {}
export const contractVersion = () => 0;

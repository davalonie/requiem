// «Aleatorio» in Ajustes (#65): how the shuffle button orders the queue. Kept per device; Core does the ordering.
import {writable} from 'svelte/store';

const KEY = 'requiem:shuffle-mode';
export const SHUFFLE_MODES = ['classic', 'smart'];
const storage = () => globalThis.localStorage;
const known = value => SHUFFLE_MODES.includes(value) ? value : 'classic';

function read() {
  try { return known(storage()?.getItem(KEY)); } catch { return 'classic'; }
}

export const shuffleMode = writable(read());

export function keepShuffleMode(value) {
  shuffleMode.set(known(value));
  try { storage()?.setItem(KEY, known(value)); } catch { /* Private browsing: only for this visit. */ }
}

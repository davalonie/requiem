// Which copy of a library song this browser plays (#70). Requiem Core decides it, with the same rules as the
// apps; here is only what the browser knows: its connection, the person's choice and which formats it plays.
import { writable, get } from 'svelte/store';
import { streamUrl } from '../api.js';

const KEY = 'music:data-saver';
const CHOICES = ['no', 'datos', 'siempre'];

function saved() {
  try {
    const value = localStorage.getItem(KEY);
    return CHOICES.includes(value) ? value : 'datos';
  } catch { return 'datos'; }
}

/** «Ahorro de datos» of this browser: no, datos (mobile data) or siempre. */
export const dataSaver = writable(saved());

export function setDataSaver(value) {
  if (!CHOICES.includes(value)) return;
  dataSaver.set(value);
  try { localStorage.setItem(KEY, value); } catch { /* It applies until the page is closed. */ }
}

/** Only some browsers say what network they use. */
export const knowsNetwork = (nav = globalThis.navigator) => typeof nav?.connection?.type === 'string';

export function connection(nav = globalThis.navigator) {
  const c = nav?.connection;
  return {
    online: true, // A browser keeps no songs: it always asks, and the failure tells.
    metered: c?.type === 'cellular' || c?.saveData === true,
    poor: c?.downlink > 0 && c.downlink < 0.2, // Mbit/s, the threshold of the Android app.
  };
}

/** Opus in MP4: the format of the data-saving copy. */
const playsSaving = audio => !audio?.canPlayType || audio.canPlayType('audio/mp4; codecs="opus"') !== '';

export function createCopies(copies, account, {audio = null, now = Date.now, network = connection} = {}) {
  const request = (id, resumed = false) => JSON.stringify({account, track: {source: 'navidrome', id}, resumed,
    connection: network(), saver: get(dataSaver)});
  const asked = new Map(); // address → variant, of the last loads
  const address = (id, choice) => {
    if (!choice) return null;
    const url = streamUrl(id, choice.variant);
    asked.delete(url); asked.set(url, choice.variant);
    if (asked.size > 50) asked.delete(asked.keys().next().value);
    return url;
  };
  const refused = (id, variant) => JSON.parse(copies.refused(request(id), variant, now()));
  return {
    /** `resumed`: the same play goes on, with the same copy. */
    url(id, resumed) {
      let choice = JSON.parse(copies.choose(request(id, resumed), now()));
      if (choice?.variant === 'ahorro' && !playsSaving(audio)) choice = refused(id, 'ahorro');
      return address(id, choice) || streamUrl(id);
    },
    /** The server or the browser could not start with `url`: the next copy, or null after the last one. */
    other(id, url) {
      const variant = asked.get(url);
      return variant ? address(id, refused(id, variant)) : null;
    },
    saving: () => playsSaving(audio) && copies.saving(request('')),
  };
}

/** Has the server make the data-saving copies of the next songs, so that they start at once: one request per set. */
export function createSavingPreparation(ask) {
  let asked = '';
  return ids => {
    const set = ids.join('\n');
    if (!ids.length || set === asked) return;
    asked = set;
    void ask(ids).catch(() => { /* They will be made when they are played. */ });
  };
}

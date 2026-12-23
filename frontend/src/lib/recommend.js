// What a person asks of the recommendations: a radio of a song or an artist, and what not to suggest (#87).
import {writable} from 'svelte/store';
import {api, toQueueTrack} from './homelab.js';
import {tr} from './i18n.js';
import {beginPlayRequest, playQueue} from './stores/playerStore.js';
import {showToast} from './stores/toastStore.js';

/** What this account does not want suggested, once read: {artists: [name], tracks: [reference]}. */
export const blocks = writable(null);

export const sameArtist = (a, b) => {
  const plain = name => String(name || '').normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase().replace(/\s+/g, ' ').trim();
  return plain(a) !== '' && plain(a) === plain(b);
};

export async function loadBlocks() {
  const answer = await api.blocks();
  blocks.set(answer);
  return answer;
}

/** Stops or resumes suggesting {track} or {artist}. The generated lists change at once in the server. */
export async function setBlocked(what, blocked) {
  blocks.set(await api.block(what, blocked));
  globalThis.window?.dispatchEvent(new Event('music-recommendations'));
}

/** The same with a notice, which takes it back. */
export async function stopSuggesting(what, name) {
  try {
    await setBlocked(what, true);
    showToast(tr('recommend.blocked', {name}), 'info', () => setBlocked(what, false).catch(e => showToast(e.message, 'error')));
  } catch (e) { showToast(e.message, 'error'); }
}

/** The queue of a radio: the song it is about first, when it is about one. */
export function radioQueue(items, name, song = null) {
  const from = tr('recommend.radioOf', {name});
  return [...(song ? [{...song, _from: from}] : []), ...items.map(i => ({...toQueueTrack(i.track, i.cover), _from: from}))];
}

let asked = 0;
/** Plays the radio of `song` ({track} is its reference) or of an artist. A later request wins over a slow one. */
export async function playRadio(about, name, song = null) {
  const mine = ++asked;
  showToast(tr('recommend.preparing', {name}));
  try {
    const epoch = await beginPlayRequest();
    const {items} = await api.radio(about);
    if (mine !== asked) return;
    if (!items.length) return showToast(tr('recommend.nothing', {name}), 'error');
    await playQueue(radioQueue(items, name, song), 0, epoch);
  } catch (e) { if (mine === asked) showToast(e.message, 'error'); }
}

export const isBlocked = (list, artist) => !!list?.artists.some(name => sameArtist(name, artist));

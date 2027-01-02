// «Guardar en una playlist» as in the app (AddToPlaylistSheet): Tus favoritos and your library playlists, ticked
// where the song already is, and the lists Requiem keeps (the shared ones are these); a YouTube preview is downloaded first. The players' + / ✓ asks the server whether the
// song is saved anywhere (GET /api/playlists/membership?summary=true).
import {writable, get} from 'svelte/store';
import {tr} from './i18n.js';
import {call, library, download, status, getSession} from './api.js';
import {api, fromQueueTrack} from './homelab.js';
import {decodeCopies, encodeCopies, withCopy, withoutCopy, saveTarget, exactCopy} from './previewCopies.js';
import {mobile} from './native.js';
import {phoneOnline} from './stores/connection.js';

export {saveTarget};
export const FAVORITES = ':favoritos';
/** How the sheet names a list Requiem keeps, among Navidrome's ids. */
export const mixedId = id => `mixed:${id}`;
/** The track whose sheet is open, or null. */
export const saveSheet = writable(null);
/** saved[key] = true / false once known; key is the library id or «preview|videoId». */
export const saved = writable({});

const COPIES_KEY = 'requiem:copias';
const account = () => getSession()?.userId || getSession()?.username || '';
function readCopies() { try { return decodeCopies(localStorage.getItem(COPIES_KEY), account()); } catch { return new Map(); } }
function writeCopies(copies) { try { localStorage.setItem(COPIES_KEY, encodeCopies(copies, account())); } catch { /* Only costs a new download. */ } }

const keyOf = target => target.kind === 'library' ? target.id : `preview|${target.videoId}`;
/** The library song behind this target, if there is one. */
export const localCopy = target => !target ? null : target.kind === 'library' ? target.id : readCopies().get(target.videoId) || null;

const asking = new Map();
// On the phone, unanswered questions (no connection yet when the app opens, the server out of reach) are asked
// again after 1, 2, 4, 8 and 16 s, and when the connection comes back, so the ✓ needs no press of play to show up.
const failed = new Map();
const RETRIES = 5;
/** Fills `saved` for the track; repeated calls while one is pending share it. */
export function checkSaved(track, force = false) {
  const target = saveTarget(track);
  if (!target) return;
  const key = keyOf(target);
  if (!force && (key in get(saved) || asking.has(key))) return;
  const local = localCopy(target);
  if (!local) { saved.update(s => ({...s, [key]: false})); return; }
  const pending = call(`/api/playlists/membership?song=${encodeURIComponent(local)}&summary=true&mixed=true`)
    .then(r => { failed.delete(key); saved.update(s => ({...s, [key]: !!r?.saved})); })
    .catch(() => {
      // Unknown for now: the button keeps showing + (and, on the phone, asks again).
      if (!mobile) return;
      const tries = (failed.get(key)?.tries || 0) + 1;
      failed.set(key, {track, tries});
      if (tries <= RETRIES) setTimeout(() => { if (failed.get(key)?.tries === tries) checkSaved(track); }, 1000 * 2 ** (tries - 1));
    })
    .finally(() => asking.delete(key));
  asking.set(key, pending);
}
/** The connection is back: what could not be asked before is asked now. */
export function recheckUnanswered() {
  for (const [key, {track}] of failed) if (!asking.has(key)) checkSaved(track);
}
let wasOnline = true;
phoneOnline.subscribe(online => { if (online && !wasOnline) recheckUnanswered(); wasOnline = online; });

/** A copy deleted from the library since is forgotten, so saving downloads the song again. */
async function stillThere(target, track, local) {
  if (target.kind === 'library') return true;
  try {
    const found = (await library('search3', {query: track.title, songCount: 100, albumCount: 0, artistCount: 0})).searchResult3?.song || [];
    if (found.some(s => s.id === local)) return true;
  } catch { return true; }   // Without an answer, keep it: the server says the truth on save.
  writeCopies(withoutCopy(readCopies(), target.videoId));
  return false;
}

/** Playlists of this account and where the song already is. */
export async function loadSheet(track) {
  const target = saveTarget(track);
  if (!target) throw new Error(tr('save.cannot'));
  const me = getSession()?.username;
  const [listing, own] = await Promise.all([library('getPlaylists'), api.playlists().catch(() => ({playlists: []}))]);
  const playlists = [...(listing.playlists?.playlist || []).filter(p => p.owner === me),
    ...own.playlists.map(p => ({...p, id: mixedId(p.id), songCount: p.item_count}))];
  let local = localCopy(target);
  if (local && !(await stillThere(target, track, local))) local = null;
  const included = new Set();
  if (local) {
    const m = await call(`/api/playlists/membership?song=${encodeURIComponent(local)}&mixed=true`);
    if (m.favorite) included.add(FAVORITES);
    for (const id of m.playlists || []) included.add(id);
    for (const id of m.mixed || []) included.add(mixedId(id));
  }
  // The players' + / ✓ follows what the sheet has just seen (for example, a copy deleted since).
  saved.update(st => ({...st, [keyOf(target)]: included.size > 0}));
  return {playlists, included, needsDownload: !local};
}

const wait = ms => new Promise(r => setTimeout(r, ms));
/** Downloads a preview into the library and returns its song id (the app's downloadForPlaylist). */
async function downloadCopy(target, track, onNote) {
  onNote(tr('save.downloading', {title: track.title}));
  let job = null;
  try { job = (await download(target.videoId, track.artist || '', track.title || '', 'youtube_music', track.album || '')).jobId; }
  catch (e) { if (e.status !== 409) throw new Error(tr('save.startFailed')); }   // 409: already in the library.
  if (job) {
    const until = Date.now() + 180_000;
    for (;;) {
      const state = (await status(job)).status;
      if (state === 'done') break;
      if (state === 'error' || state === 'cancelled') throw new Error(tr('save.downloadFailed', {title: track.title}));
      if (Date.now() > until) throw new Error(tr('save.stillPending'));
      await wait(1500);
    }
  }
  const found = (await library('search3', {query: track.title, songCount: 100, albumCount: 0, artistCount: 0})).searchResult3?.song || [];
  const id = exactCopy(found, track);
  if (!id) throw new Error(tr('save.ambiguous'));
  writeCopies(withCopy(readCopies(), target.videoId, id));
  onNote('');
  return id;
}

/** A list with this library song at its end, or without it. The list itself when there is nothing to do. */
export function withSong(list, song, add) {
  const same = i => i.track.source === 'navidrome' && i.track.source_id === song.source_id;
  if (list.items.some(same) === add) return list;
  return {...list, items: add ? [...list.items, {id: crypto.randomUUID(), track: song}] : list.items.filter(i => !same(i))};
}

/** Applies the ticks that changed. Returns the failures (empty when all went well) and what is now included. */
export async function saveChanges(track, included, selected, onNote = () => {}) {
  const target = saveTarget(track);
  const local = localCopy(target) || await downloadCopy(target, track, onNote);
  const song = {...fromQueueTrack(track), source: 'navidrome', source_id: local};
  const now = new Set(included), failures = [];
  for (const id of new Set([...selected].filter(x => !included.has(x)).concat([...included].filter(x => !selected.has(x))))) {
    const add = selected.has(id);
    try {
      if (id === FAVORITES) await library(add ? 'star' : 'unstar', {id: local});
      else if (id.startsWith(mixedId(''))) await api.change(id.slice(mixedId('').length), list => withSong(list, song, add));
      else await call(`/api/playlists/${encodeURIComponent(id)}/membership`, {method: 'PUT', body: JSON.stringify({song: local, included: add})});
      if (add) now.add(id); else now.delete(id);
    } catch { failures.push(tr('save.changeFailed')); }
  }
  saved.update(s => ({...s, [keyOf(target)]: now.size > 0}));
  return {failures, included: now};
}

export async function createPlaylist(name) {
  await library('createPlaylist', {name});
}

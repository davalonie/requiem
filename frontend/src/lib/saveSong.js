// «Guardar en una playlist»: Tus favoritos, your library playlists and the lists Requiem keeps (the shared ones are
// these), ticked where the song already is. A tick is saved at once and sent behind (saveQueue.js); a YouTube preview
// is downloaded first. The players' + / ✓ asks the server whether the song is saved anywhere
// (GET /api/playlists/membership?summary=true).
import {writable, get} from 'svelte/store';
import {tr} from './i18n.js';
import {call, library, download, getSession} from './api.js';
import {api, fromQueueTrack} from './homelab.js';
import {decodeCopies, encodeCopies, withCopy, withoutCopy, saveTarget, exactCopy} from './previewCopies.js';
import {mobile} from './native.js';
import {uuid} from './uuid.js';
import {phoneOnline} from './stores/connection.js';
import {showToast} from './stores/toastStore.js';
import {createSaveQueue, Final, isNewList, Later} from './saveQueue.js';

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

export const keyOf = target => target.kind === 'library' ? target.id : `preview|${target.videoId}`;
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
    .then(r => { failed.delete(key); if (!wanted(key)) saved.update(s => ({...s, [key]: !!r?.saved})); })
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
phoneOnline.subscribe(online => { if (online && !wasOnline) { recheckUnanswered(); queue.kick(); } wasOnline = online; });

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

/** A list with this library song at its end, or without it. The list itself when there is nothing to do. */
export function withSong(list, song, add) {
  const same = i => i.track.source === 'navidrome' && i.track.source_id === song.source_id;
  if (list.items.some(same) === add) return list;
  return {...list, items: add ? [...list.items, {id: uuid(), track: song}] : list.items.filter(i => !same(i))};
}

// What is being saved -------------------------------------------------------------------------------------------------

/** Without an answer in this time, it is as if nobody had answered. */
const PATIENCE = 30_000;
const soon = () => AbortSignal.timeout ? {signal: AbortSignal.timeout(PATIENCE)} : {};
const JOB_LOOK = 1.5, BUSY_LOOK = 5, SCAN_LOOKS = 6;

/** What a refusal means for the queue. `gone`: the reason when what it was about is not there. */
function verdict(e, gone) {
  if (e instanceof Later || e instanceof Final) return e;
  if (e.status === 404 || e.code === 70) return new Final(gone);
  if (e.status === 403 || e.code === 50) return new Final('save.notAllowed');
  if ([400, 410, 413, 422, 423].includes(e.status)) return new Final('save.refused');
  return new Later(!e.status && e.code === undefined);
}
async function ask(work, gone = 'save.listGone') {
  let timer;
  const silence = new Promise((_, no) => { timer = setTimeout(() => no(new Later(true)), PATIENCE + 2000); });
  try { return await Promise.race([work(), silence]); }
  catch (e) { throw verdict(e, gone); }
  finally { clearTimeout(timer); }
}

const MIXED_LIMIT = 500;
async function put(list, id, track, on) {
  if (list === FAVORITES) return ask(() => library(on ? 'star' : 'unstar', {id}, soon()), 'save.songGone');
  if (!list.startsWith(mixedId(''))) return ask(() => call(`/api/playlists/${encodeURIComponent(list)}/membership`,
    {method: 'PUT', body: JSON.stringify({song: id, included: on}), ...soon()}));
  const song = {...fromQueueTrack(track), source: 'navidrome', source_id: id};
  return ask(() => api.change(list.slice(mixedId('').length), now => {
    const next = withSong(now, song, on);
    if (next !== now && next.items.length > MIXED_LIMIT) throw new Final('save.full');
    return next;
  }));
}

/** The library song of a YouTube preview, downloading it first. Without blocking anybody: it looks and comes back. */
const looks = new Map();
async function fetchCopy(track, job, keepJob) {
  const {videoId} = saveTarget(track);
  if (!job) {
    try {
      job = (await download(videoId, track.artist || '', track.title || '', 'youtube_music', track.album || '', false, soon())).jobId;
      keepJob(job);
    } catch (e) {
      // Somebody else asked for it a moment ago: when it ends, it is in the library.
      if (e.status === 409 && /in progress/.test(e.detail || '')) throw new Later(false, BUSY_LOOK);
      if (e.status !== 409) throw verdict(e, 'save.startFailed');
    }
  }
  if (job) {
    let state;
    try { state = (await call(`/api/status/${encodeURIComponent(job)}`, soon())).status; }
    catch (e) { if (e.status === 404) { keepJob(null); throw new Later(false, JOB_LOOK); } throw verdict(e, 'save.startFailed'); }
    if (state === 'error' || state === 'cancelled') throw new Final(state === 'error' ? 'save.downloadFailed' : 'save.downloadCancelled', true);
    if (state !== 'done') throw new Later(false, JOB_LOOK);
  }
  const found = (await ask(() => library('search3', {query: track.title, songCount: 100, albumCount: 0, artistCount: 0}, soon()))).searchResult3?.song || [];
  const id = exactCopy(found, track);
  if (!id) {
    const times = (looks.get(videoId) || 0) + 1;
    if (times < SCAN_LOOKS) { looks.set(videoId, times); throw new Later(false, JOB_LOOK); }
    looks.delete(videoId);
    throw new Final('save.ambiguous', true);
  }
  looks.delete(videoId);
  writeCopies(withCopy(readCopies(), videoId, id));
  return id;
}

const ownLists = async () => ((await library('getPlaylists', {}, soon())).playlists?.playlist || []).filter(p => p.owner === getSession()?.username);

/** The song as the queue keeps it: what saving and finding it need, and its cover. */
const kept = ({id, title, artist, album, duration, coverArt, artists, isrc, musicBrainzId, _previewUrl, _previewThumb, _musicTrack}) =>
  JSON.parse(JSON.stringify({id, title, artist, album, duration, coverArt, artists, isrc, musicBrainzId, _previewUrl, _previewThumb, _musicTrack}));

export const queue = createSaveQueue({
  storage: {getItem: k => localStorage.getItem(k), setItem: (k, v) => localStorage.setItem(k, v), removeItem: k => localStorage.removeItem(k)},
  account,
  local: track => localCopy(saveTarget(track)),
  put, fetch: fetchCopy,
  lists: () => ask(ownLists),
  create: (name, requiemAttempt) => ask(async () => (await library('createPlaylist', {name, requiemAttempt}, soon())).playlist?.id || null, 'save.refused'),
  // Two tabs at once would make the same playlist twice.
  only: (name, work) => globalThis.navigator?.locks ? navigator.locks.request(name, work) : work(),
  settled: (key, list, on, track) => {
    const place = places.get(`${account()} ${key}`);
    if (place) places.set(`${account()} ${key}`, toggled(place, list, on));
    sheet.update(s => s?.key !== key ? s : {...s, included: toggled(s.included, list, on),
      playlists: s.included.has(list) === on ? s.playlists
        : s.playlists.map(p => p.id === list ? {...p, songCount: Math.max(0, (p.songCount || 0) + (on ? 1 : -1))} : p)});
    if (!wanted(key)) checkSaved(track, true);
  },
  created: (id, real, name) => sheet.update(s => s && {...s, playlists: [
    ...s.playlists.filter(p => p.id !== id && p.id !== real), {...(s.playlists.find(p => p.id === real) || {name, songCount: 0}), id: real}]}),
  failed: ({key, track, name, lists, reason, retry}) => {
    sheet.update(s => s && name ? {...s, playlists: s.playlists.filter(p => p.id !== key)} : s);
    if (!name && !wanted(key)) checkSaved(track, true);
    if (!name && get(sheet)?.key === key) return;      // Its row says so.
    const why = tr(reason);
    const message = name ? tr('save.notCreated', {name, reason: why})
      : lists.length === 1 && lists[0].name ? tr('save.notSavedIn', {title: track.title, list: lists[0].name, reason: why})
      : tr('save.notSaved', {title: track.title, reason: why});
    showToast(message, 'error', retry ? () => lists.forEach(list => queue.retry(key, list.id)) : null, {label: tr('common.retry')});
  },
});
const toggled = (set, id, on) => { const next = new Set(set); if (on) next.add(id); else next.delete(id); return next; };
/** Whether something is on its way for this song. */
const wanted = key => Object.keys(queue.pending(key)).length > 0;
// The players' ✓ does not wait for the server: what is on its way to a list counts as saved.
queue.subscribe(({songs}) => {
  const on = Object.entries(songs).filter(([, lists]) => Object.values(lists).some(l => l.on && l.phase !== 'failed')).map(([key]) => key);
  const now = get(saved);
  if (on.some(key => !now[key])) saved.set({...now, ...Object.fromEntries(on.map(key => [key, true]))});
});

/** Goes on with what was left to send, in this account. Called with the person already in. */
export function startSaving() {
  queue.start();
  const back = () => { if (document.visibilityState !== 'hidden') queue.kick(); };
  const other = e => { if (e.key?.startsWith('requiem:por-guardar:')) queue.refresh(); };
  addEventListener('online', back); document.addEventListener('visibilitychange', back); addEventListener('storage', other);
  return () => { removeEventListener('online', back); document.removeEventListener('visibilitychange', back); removeEventListener('storage', other); };
}

// The sheet ------------------------------------------------------------------------------------------------------------

/**
 * What the open sheet shows: {key, track, playlists, included, known, problem}. `known`: the server has said where the
 * song is. Opening it does not wait: the playlists seen last time come first, also without a connection.
 */
export const sheet = writable(null);
const LISTS_KEY = 'requiem:playlists-vistas';
function lastLists() {
  try { const d = JSON.parse(localStorage.getItem(LISTS_KEY)); return d?.account === account() && Array.isArray(d.lists) ? d.lists : null; }
  catch { return null; }
}
function keepLists(lists) {
  const few = lists.slice(0, 500).map(({id, name, songCount, coverArt, covers, members}) => ({id, name, songCount, coverArt, covers, members}));
  try { localStorage.setItem(LISTS_KEY, JSON.stringify({account: account(), lists: few})); } catch { /* Only costs seeing them without a connection. */ }
}
/** Where each song was the last time, while this page lives. */
const places = new Map();
const PLACES = 200;

export async function openSheet(track) {
  const target = saveTarget(track);
  if (!target) { sheet.set({key: '', track, playlists: [], included: new Set(), known: false, problem: 'save.cannot'}); return; }
  const key = keyOf(target), who = account();
  const place = places.get(`${who} ${key}`);
  sheet.set({key, track, playlists: lastLists() || [], included: place || new Set(), known: !!place || !localCopy(target), loading: true, problem: ''});
  const mine = () => get(sheet)?.track === track && account() === who;
  const show = patch => { if (mine()) sheet.update(s => ({...s, ...patch})); };
  // The playlists and the ticks come apart, each when it is known.
  const listing = (async () => {
    const [own, mixed] = await Promise.all([ownLists(), api.playlists().catch(() => null)]);
    // Without an answer about the lists Requiem keeps, the ones seen before stay.
    const theirs = mixed ? mixed.playlists.map(p => ({...p, id: mixedId(p.id), songCount: p.item_count}))
      : (lastLists() || []).filter(p => p.id.startsWith(mixedId('')));
    const playlists = [...own, ...theirs];
    if (account() === who) keepLists(playlists);
    show({playlists});
  })();
  const ticks = (async () => {
    let local = localCopy(target);
    if (local && !(await stillThere(target, track, local))) local = null;
    const included = new Set();
    if (local) {
      const m = await call(`/api/playlists/membership?song=${encodeURIComponent(local)}&mixed=true`, soon());
      if (m.favorite) included.add(FAVORITES);
      for (const id of m.playlists || []) included.add(id);
      for (const id of m.mixed || []) included.add(mixedId(id));
    }
    show({included, known: true});
    places.delete(`${who} ${key}`); places.set(`${who} ${key}`, included);
    if (places.size > PLACES) places.delete(places.keys().next().value);
    // The players' + / ✓ follows what the sheet has just seen (for example, a copy deleted since).
    if (account() === who && !wanted(key)) saved.update(st => ({...st, [key]: included.size > 0}));
  })();
  const problems = (await Promise.allSettled([listing, ticks])).filter(r => r.status === 'rejected').map(r => r.reason);
  show({loading: false, problem: !problems.length ? '' : problems.some(e => e.status) ? 'save.checkFailed' : 'save.noConnection'});
}
export const closeSheet = () => { sheet.set(null); saveSheet.set(null); };

/** The tick of a list changes now; the server hears of it behind. */
export function toggleIn(list, listName, on) {
  const s = get(sheet);
  if (!s?.key) return;
  queue.want(s.key, kept(s.track), list, on, {base: s.known ? s.included.has(list) : undefined, listName});
  if (!on) {
    // The players' ✓ goes when no list is left with it.
    const lists = get(queue).songs[s.key] || {}, state = new Set(s.included);
    for (const [id, l] of Object.entries(lists)) if (l.on && l.phase !== 'failed') state.add(id); else state.delete(id);
    if (s.known && !state.size) saved.update(v => ({...v, [s.key]: false}));
  }
}
/** A new playlist with the song already in it. */
export function createWith(name) {
  const id = queue.make(name);
  sheet.update(s => s && {...s, playlists: [...s.playlists, {id, name, songCount: 0}]});
  toggleIn(id, name, true);
  return id;
}
export {isNewList};

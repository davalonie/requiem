// What «Guardar en una playlist» still has to tell the server. Each entry says how things must end up («this song
// must be in this playlist», or must not), never «add one more», so sending it twice changes nothing. It is kept per
// account on the device until the server confirms it, also after closing Requiem.
//
// On the phone this sits on top of the native side: what that one answers by itself without a connection counts as
// confirmed here, and it is the one that sends it.
import {writable} from 'svelte/store';
import {uuid} from './uuid.js';

/** A playlist the server does not have yet goes by an id that starts like this. */
export const NEW_LIST = 'new:';
export const isNewList = id => id.startsWith(NEW_LIST);

/** Not now: it is tried again. `offline` when nobody answered. */
export class Later extends Error {
  constructor(offline = false, seconds = 0) { super('later'); this.offline = offline; this.seconds = seconds; }
}
/** It will never work as it is. `retry`: whether asking for it again makes sense. */
export class Final extends Error {
  constructor(reason, retry = false) { super(reason); this.retry = retry; }
}

/** How long to wait before each new try, in seconds. The last one repeats. */
export const WAITS = [2, 5, 10, 30, 60, 120, 300];
/** A change that takes longer than this says «Guardando…». */
export const SLOW = 700;
const AT_ONCE = 3;
const empty = () => ({songs: {}, made: {}});

/**
 * @param d.storage   localStorage, or anything like it
 * @param d.account   () => the id of the person who is in, or ''
 * @param d.put       (list, song id, track, on): leaves the song in the list, or out of it
 * @param d.local     track => its library song id, or null when it has to be downloaded first
 * @param d.fetch     (track, job, keepJob) => the library song id, once it is downloaded
 * @param d.lists     () => the person's own playlists, [{id, name, songCount}]
 * @param d.create    (name, attempt) => the id of the new playlist, or null when the answer does not say. The same
 *                    attempt never makes two
 * @param d.settled   (song key, list, on, track): the server has it
 * @param d.created   (new id, real id, name)
 * @param d.failed    ({key, track, lists: [{id, name}], name?, reason, retry})
 * All of them throw `Later` or `Final`.
 */
export function createSaveQueue(d) {
  const now = d.now || (() => Date.now());
  const setTimer = d.setTimer || ((f, ms) => setTimeout(f, ms));
  const clearTimer = d.clearTimer || (timer => clearTimeout(timer));
  const only = d.only || ((name, work) => work());
  const name = owner => `requiem:por-guardar:${owner}`;
  // Without room on the device (or with storage switched off) it is at least kept while this page lives.
  const inMemory = new Map();
  const working = new Map();      // what is being sent, by «account key»
  const rests = new Map();        // and what waits for its next try: {times, offline, asked, timer}
  const failures = new Map();     // «key list» → {reason, retry, on, name}
  const ids = {};                 // new id → real id, for a sheet that is open
  const view = writable({songs: {}, made: {}, ids});
  let owner = '';

  function read(who = owner) {
    if (!who) return empty();
    if (inMemory.has(who)) return structuredClone(inMemory.get(who));
    try {
      const data = JSON.parse(d.storage.getItem(name(who)) || 'null');
      if (data && typeof data.songs === 'object' && typeof data.made === 'object') return {...empty(), ...data};
    } catch { /* Damaged: nothing can be made of it. */ }
    return empty();
  }
  function write(data, who = owner) {
    if (!who) return;
    for (const [key, song] of Object.entries(data.songs)) if (!Object.keys(song.wants).length) delete data.songs[key];
    const nothing = !Object.keys(data.songs).length && !Object.keys(data.made).length;
    try {
      if (nothing) d.storage.removeItem(name(who)); else d.storage.setItem(name(who), JSON.stringify(data));
      inMemory.delete(who);
    } catch { inMemory.set(who, structuredClone(data)); }
    publish();
  }
  const change = (edit, who) => { const data = read(who), result = edit(data); write(data, who); return result; };

  function publish() {
    const data = read(), songs = {};
    for (const [key, song] of Object.entries(data.songs)) {
      const rest = rests.get(`${owner} ${key}`), waiting = rest && !rest.asked ? rest : null;
      const download = !d.local(song.track) && Object.values(song.wants).some(w => w.on);
      songs[key] = Object.fromEntries(Object.entries(song.wants).map(([list, w]) => [list, {on: w.on, base: w.base,
        phase: waiting ? (waiting.offline ? 'offline' : 'later') : download || now() - w.at >= SLOW ? 'slow' : 'sending'}]));
    }
    for (const [at, failure] of failures) {
      const [who, key, list] = JSON.parse(at);
      if (who === owner && !songs[key]?.[list]) (songs[key] ||= {})[list] = {on: !failure.on, phase: 'failed', reason: failure.reason, retry: failure.retry};
    }
    view.set({songs, made: data.made, ids: {...ids}});
  }

  /** The song must be in the list (`on`) or out of it. `base`: where it was, as far as it is known. */
  function want(key, track, list, on, {base, listName = ''} = {}) {
    if (owner !== d.account()) start();
    if (!owner) return;
    failures.delete(JSON.stringify([owner, key, list]));
    change(data => {
      const song = data.songs[key] ||= {track, wants: {}};
      const before = song.wants[list];
      const from = before ? before.base : base;
      // Back to how it was before anything left this device: nothing to say.
      if (!before?.sent && from === on) delete song.wants[list];
      else song.wants[list] = {on, base: from, name: listName || before?.name || '', at: now(), ...(before?.sent ? {sent: true} : {})};
    });
    setTimer(publish, SLOW + 20);
    again(key);
  }

  /** A playlist with this name, as soon as it can be. Returns the id it goes by until then. */
  function make(listName) {
    const id = NEW_LIST + uuid();
    change(data => { data.made[id] = {name: listName}; });
    again(id);
    return id;
  }

  function retry(key, list) {
    const at = JSON.stringify([owner, key, list]), failure = failures.get(at);
    if (!failure) return;
    want(key, failure.track, list, failure.on, {base: !failure.on, listName: failure.name});
  }

  // Sending -----------------------------------------------------------------------------------------------------------

  const current = who => who && who === owner && who === d.account();
  /** Checks that the person is still the same before each step. */
  function still(who) { if (!current(who)) throw new Later(); }

  async function send(key, who) {
    const skipped = new Map();      // Lists that cannot take it now: the others do not wait for them.
    for (;;) {
      still(who);
      const song = read(who).songs[key];
      if (!song) return;
      const wants = Object.entries(song.wants);
      const id = d.local(song.track);
      if (!id) {
        // Without the song in the library it is in no list, so there is nothing to take out.
        if (!wants.some(([, w]) => w.on)) { change(data => { delete data.songs[key]; }, who); return; }
        await d.fetch(song.track, song.job, job => change(data => { if (data.songs[key]) data.songs[key].job = job; }, who));
        continue;
      }
      const found = wants.find(([list]) => !skipped.has(list));
      if (!found) throw [...skipped.values()][0];
      const [list, wanted] = found;
      try {
        if (isNewList(list)) {
          if (!read(who).made[list]) throw new Final('save.listGone');
          await create(list, who);
          continue;
        }
        change(data => { const w = data.songs[key]?.wants[list]; if (w) w.sent = true; }, who);
        await d.put(list, id, song.track, wanted.on);
      } catch (e) {
        if (e instanceof Final) fail(who, key, [list], e);
        else if (e.offline || !current(who)) throw e;
        else skipped.set(list, e);
        continue;
      }
      // The server has it, whoever is looking now.
      change(data => {
        const w = data.songs[key]?.wants[list];
        if (!w) return;
        if (w.on === wanted.on) delete data.songs[key].wants[list];
        else { w.base = wanted.on; delete w.sent; }   // Changed again meanwhile.
      }, who);
      if (current(who)) d.settled?.(key, list, wanted.on, song.track);
    }
  }

  const creating = new Map();
  function create(id, who) {
    if (!creating.has(id)) creating.set(id, only(name(who) + id, () => createOnce(id, who)).finally(() => creating.delete(id)));
    return creating.get(id);
  }
  async function createOnce(id, who) {
    still(who);
    const list = read(who).made[id];
    if (!list) return;
    const there = await d.lists();
    still(who);
    // It was asked for before and the answer was lost: a list with its name, empty, that was not there then.
    let real = list.known && there.find(p => p.name === list.name && !p.songCount && !list.known.includes(p.id))?.id;
    if (!real) {
      change(data => { if (data.made[id]) data.made[id].known = there.map(p => p.id); }, who);
      real = await d.create(list.name, id.slice(NEW_LIST.length));
      if (!real) throw new Later();    // The next try finds it among the lists.
    }
    ids[id] = real;
    change(data => {
      delete data.made[id];
      for (const song of Object.values(data.songs)) if (song.wants[id]) { song.wants[real] = song.wants[id]; delete song.wants[id]; }
      // Another one with the same name is not this one.
      for (const other of Object.values(data.made)) other.known?.push(real);
    }, who);
    if (current(who)) d.created?.(id, real, list.name);
  }

  /** It is taken off what has to be sent, and the person is told. */
  function fail(who, key, lists, error) {
    const song = read(who).songs[key];
    if (!song) return;
    const gone = lists.filter(list => song.wants[list]).map(list => ({id: list, ...song.wants[list]}));
    for (const w of gone) failures.set(JSON.stringify([who, key, w.id]), {reason: error.message, retry: error.retry, on: w.on, name: w.name, track: song.track});
    change(data => { for (const w of gone) delete data.songs[key]?.wants[w.id]; if (data.songs[key]) delete data.songs[key].job; }, who);
    if (current(who) && gone.length) d.failed?.({key, track: song.track, lists: gone, reason: error.message, retry: error.retry});
  }

  async function work(key, who) {
    const at = `${who} ${key}`;
    try { await (isNewList(key) ? create(key, who) : send(key, who)); rests.delete(at); }
    catch (e) {
      if (!current(who)) { rests.delete(at); return; }
      if (e instanceof Final) {
        rests.delete(at);
        if (isNewList(key)) {
          const made = read(who).made[key];
          change(data => { delete data.made[key]; for (const song of Object.values(data.songs)) delete song.wants[key]; }, who);
          if (made) d.failed?.({key, name: made.name, lists: [], reason: e.message, retry: false});
        } else {
          // The song itself: every list it was meant for.
          const wants = read(who).songs[key]?.wants || {};
          fail(who, key, Object.keys(wants).filter(list => wants[list].on), e);
        }
        return;
      }
      if (!(e instanceof Later)) console.warn('save queue', e);
      // A download on its way says when to look again, and that is not a failure.
      const asked = !!e.seconds && !e.offline, times = (rests.get(at)?.times || 0) + (asked ? 0 : 1);
      const seconds = e.seconds || WAITS[Math.min(times, WAITS.length) - 1];
      rests.set(at, {times, offline: !!e.offline, asked, timer: setTimer(() => { if (who === owner) again(key); }, 1000 * seconds)});
    }
  }

  /** Sends this one now, unless it is already on its way. */
  function again(key) {
    const at = `${owner} ${key}`, rest = rests.get(at);
    if (rest?.timer) { clearTimer(rest.timer); rest.timer = null; }
    const data = read();
    if (!data.songs[key] && !data.made[key]) rests.delete(at);
    else if (owner && !working.has(at) && working.size < AT_ONCE) {   // Otherwise, whoever ends first goes on with it.
      working.set(at, work(key, owner).finally(() => { working.delete(at); publish(); next(); }));
    }
    publish();
  }
  /** What nobody is sending and has no time to wait for. */
  function next() {
    const data = read();
    for (const key of [...Object.keys(data.made), ...Object.keys(data.songs)]) {
      const at = `${owner} ${key}`;
      if (!working.has(at) && !rests.get(at)?.timer) again(key);
    }
  }

  /** The person who is in now, with what was left from before. */
  function start() {
    const who = d.account() || '';
    if (who !== owner) { for (const rest of rests.values()) if (rest.timer) clearTimer(rest.timer); rests.clear(); }
    owner = who;
    publish(); next();
  }
  /** The connection may be back: everything is tried at once. */
  function kick() {
    if (!owner || owner !== d.account()) return start();
    const data = read();
    for (const key of [...Object.keys(data.made), ...Object.keys(data.songs)]) again(key);
  }
  /** Resolves when nothing is being sent (not when nothing is left). */
  async function idle() { while (working.size) await Promise.all(working.values()); }

  return {subscribe: view.subscribe, want, make, retry, start, kick, idle, refresh: publish,
    pending: key => read().songs[key]?.wants || {}};
}

// The music kept on this computer (src-tauri/src/desktop/downloads.rs) and whether the server answers.
import { writable, get } from 'svelte/store';

export function createKept(ask, listen) {
  /** `rows`: what was chosen. `songs`: done, pending or failed, by id. `problem`: offline or disk. */
  const state = writable({rows: [], songs: {}, bytes: 0, problem: null});
  const reachable = writable(true);
  const online = () => get(reachable);
  const ready = () => Object.entries(get(state).songs).filter(([, how]) => how === 'done').map(([id]) => id);

  // One at a time, and once more when something changed meanwhile.
  let reading = null, again = false;
  function refresh() {
    if (reading) { again = true; return reading; }
    reading = ask('downloads_state').then(now => state.set(now)).catch(() => {})
      .finally(() => { reading = null; if (again) { again = false; void refresh(); } });
    return reading;
  }
  // Asked once it is listening: what changes in between would be lost.
  void listen('downloads', () => void refresh()).then(refresh);
  void listen('server', ({payload}) => reachable.set(payload)).then(() => ask('server_answers')).then(answers => reachable.set(answers)).catch(() => {});

  return {
    state, reachable, online, ready, refresh,
    /** `songs` as the queue has them. Their marks of this list are not of the song. */
    keep: ({kind, id, title, subtitle = '', cover = null, songs}) => ask('downloads_keep', {chosen: {kind, id, title, subtitle,
      coverArt: cover || songs.find(s => s.coverArt)?.coverArt || null,
      songs: songs.map(song => Object.fromEntries(Object.entries(song).filter(([name]) => !name.startsWith('_'))))}}),
    remove: key => ask('downloads_remove', {key}),
    songs: key => ask('downloads_songs', {key}),
    /** The list as the server has it now: a kept one takes its new songs. */
    seen: (key, songs) => { if (get(state).rows.some(r => r.key === key)) void ask('downloads_follow', {key, songs}).catch(() => {}); },
    /** Tells when the server goes or comes, and what can play without it. */
    follow(tell) {
      let last = '';
      const look = () => {
        const now = online(), here = now ? [] : ready(), mark = JSON.stringify([now, here]);
        if (mark !== last) { last = mark; tell(now, here); }
      };
      const stops = [reachable.subscribe(look), state.subscribe(look)];
      return () => stops.forEach(stop => stop());
    },
  };
}

/** Bytes as a person reads them. */
export function size(bytes, locale) {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let n = 0;
  while (bytes >= 1000 && n < units.length - 1) { bytes /= 1000; n += 1; }
  return `${bytes.toLocaleString(locale, {maximumFractionDigits: n > 2 ? 1 : 0})} ${units[n]}`;
}

// The computer app (#66): what the page asks of src-tauri/src/desktop. Everything under /api/ needs no order: the app
// answers it from the person's server, with the session it keeps.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { tr } from '../../lib/i18n.js';
import { createDesktopAudio } from './audio.js';
import { createKept } from './kept.js';

const ERRORS = ['address', 'unreachable', 'certificate', 'redirect', 'notRequiem', 'tooMany', 'wrong', 'disabled', 'adminExists', 'failed'];

/** The page's MediaSession, shown by the system's own player and moved by the keyboard's media keys. */
function createMedia() {
  const actions = {};
  let playing = false, position = 0, song = null, told = 0, telling = Promise.resolve();
  const state = () => { told = performance.now(); void invoke('media_state', {playing, position}).catch(() => {}); };
  // One after another: the one with the duration must be the last, and its cover may arrive sooner.
  const tellSong = () => { const now = song && {...song}; telling = telling.then(() => invoke('media_song', {song: now})).catch(() => {}); };
  void listen('media', ({payload: {action, seconds}}) => {
    if (action === 'toggle') actions[playing ? 'pause' : 'play']?.();
    else if (action === 'seekby') actions.seekto?.({seekTime: position + (playing ? (performance.now() - told) / 1000 : 0) + seconds});
    else actions[action]?.({seekTime: seconds});
  });
  return {
    setActionHandler(name, handler) { actions[name] = handler; },
    set metadata(meta) {
      const next = meta && {title: meta.title, artist: meta.artist, album: meta.album, art: meta.artwork[0]?.src ?? null, duration: null};
      if (JSON.stringify({...next, duration: 0}) === JSON.stringify({...song, duration: 0})) return;
      song = next; position = 0; tellSong();
    },
    set playbackState(value) { playing = value === 'playing'; state(); },
    setPositionState(at) {
      position = at.position; state();
      if (song && song.duration !== at.duration) { song.duration = at.duration; tellSong(); }
    },
  };
}

/** A file goes out as its bytes: WebKitGTK crashes when an app reads one out of a request of its own scheme. */
export const sendable = async body => body instanceof Blob ? body.arrayBuffer() : body;

export function createDesktop() {
  return {
    audio: createDesktopAudio(invoke, heard => listen('audio', event => heard(event.payload))),
    /** In the place of `navigator`, for connectMediaSession. */
    navigator: {mediaSession: createMedia()},
    /** The music kept on this computer, and whether the server answers. */
    kept: createKept(invoke, listen),
    /** The AppImage in the system's menu: whether it is there, or null when there is nothing to add. */
    menu: {added: () => invoke('menu_entry'), keep: on => invoke('menu_entry_keep', {on})},
    version: () => invoke('version'),
    quit: () => invoke('quit'),
    sendable,
  };
}

/** What the sign-in page asks, with the names of the phone's. `signIn` answers who came in. */
export const desktopLogin = {
  defaults: () => invoke('login_defaults'),
  authentik: async () => ({enabled: false}), // The server only knows how to come back to the web and Android.
  setup: async ({server}) => ({needsAdmin: await invoke('needs_admin', {server})}),
  async signIn({server, username, password, setup}) {
    try { return await invoke('sign_in', {server, username, password, setup}); }
    catch (why) { throw new Error(tr(`login.${ERRORS.includes(why) ? why : 'failed'}`)); }
  },
};

/** Space, Ctrl+arrows, Ctrl+F and Ctrl+Q, with Command on a Mac. Not while typing, and Space not on a button, which it presses. */
export function desktopKeys({toggle, next, prev, search, quit, mac = /^Mac/.test(globalThis.navigator?.platform ?? '')}) {
  return event => {
    const [held, other] = mac ? [event.metaKey, event.ctrlKey] : [event.ctrlKey, event.metaKey];
    if (event.defaultPrevented || event.altKey || other) return;
    const typing = event.target.closest?.('input, textarea, select, [contenteditable]');
    let act;
    if (held) {
      act = {q: quit, f: search, k: search}[event.key.toLowerCase()] ?? (typing ? null : {ArrowRight: next, ArrowLeft: prev}[event.key]);
    } else if (event.key === ' ' && !typing && !event.target.closest?.('button, a, summary, [role="button"], [role="slider"], dialog')) act = toggle;
    if (!act) return;
    event.preventDefault();
    act();
  };
}

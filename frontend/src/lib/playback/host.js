// The browser's playback session (#65, #68): Requiem Core decides the queue, its order and every
// change of song; this host only translates. Svelte calls commands, the audio engine reports what
// it really did, the server answers suggestion requests. Nothing here chooses a song.
import { CONTRACT_VERSION, coreTrack, trackKey } from './tracks.js';
import { sessionClock } from './clock.js';

const EDITS = new Set(['playNext', 'enqueue', 'append', 'move', 'remove', 'undoQueued', 'skipTo']);
const PLAYING = new Set(['loading', 'buffering', 'playing']);
// Grouped skips settle after Core's window (1.5 s); a tick a little later reports them once.
const SETTLE_MS = 1600;

/**
 * @param {object} o
 * @param {Function} o.Session  WasmSession (or any class with the same methods).
 * @param {string} o.account    Opaque account key.
 * @param {object} o.engine     load/preview/play/pause/seek/stop; reports through host.player().
 * @param {Function} o.suggest  (request, known) => Promise<queue tracks> from the server.
 * @param {object} [o.storage]  localStorage-like; the session survives a reload per account.
 */
export function createPlaybackHost({Session, account, engine, suggest, storage = null, now = sessionClock(),
  schedule = setTimeout, unschedule = clearTimeout, decorate = t => t, onChange = () => {}, onSkips = () => {},
  onNowPlaying = () => {}, onListen = () => {}, today = Date.now,
  onLoad = () => {}, onStorageError = () => {}, capabilities = {}, seed = Math.floor(Math.random() * 2 ** 32)}) {
  const key = `music:playback:${account}`;
  const tracks = new Map(); // `${source}:${id}` → the track as the interface draws it.
  const heard = [];
  let core = null, snapshot = null, closed = false, tick = 0, saveTimer = 0, savedRevision = -1;
  let commandSeq = 0, previewStatus = 'loading';

  function restore() {
    if (!storage) return null;
    try {
      const raw = storage.getItem(key);
      if (!raw) return null;
      const saved = JSON.parse(raw);
      for (const [k, t] of Object.entries(saved.tracks || {})) tracks.set(k, t);
      return Session.restore(JSON.stringify(saved.core));
    } catch {
      // A damaged or older saved session starts empty: never a half-restored queue.
      try { storage.removeItem(key); } catch { /* nothing to remove */ }
      tracks.clear();
      return null;
    }
  }

  core = restore() || new Session(JSON.stringify({sessionId: `web-${seed.toString(36)}`, account, seed, capabilities}));
  snapshot = JSON.parse(core.snapshot());

  function ui(entry) {
    const t = tracks.get(trackKey(entry.track));
    const base = t || fallback(entry.track);
    return decorate({...base, _queueEntry: entry.entryId, ...(entry.origin === 'suggestion' ? {_auto: true} : {})}, entry);
  }

  function view() {
    const s = snapshot;
    const index = new Map(s.entries.map((e, i) => [e.entryId, i]));
    const queue = s.entries.map(ui);
    const currentIndex = s.current ? index.get(s.current) ?? -1 : -1;
    const preview = s.preview ? {track: detailed(s.preview), status: previewStatus} : null;
    return {
      queue, currentIndex, preview,
      order: s.order.map(id => index.get(id)),
      handPicked: s.manual.map(id => index.get(id)),
      automatic: s.entries.filter(e => e.origin === 'suggestion').map(e => ui(e).id),
      shuffle: s.shuffle !== 'off', repeat: s.repeat, continuation: s.continuation.enabled,
      playing: s.playWhenReady && PLAYING.has(s.playback),
      loading: s.playWhenReady && (s.playback === 'loading' || s.playback === 'buffering'),
      failed: s.playback === 'failed', error: s.lastError || null,
      positionMs: s.positionMs, durationMs: s.durationMs ?? null, revision: s.revision,
    };
  }

  function fallback(t) {
    // A saved entry whose details were lost still plays: library songs by id, external ones by source.
    const base = {title: t.title, artist: t.artist, album: t.album || '', duration: t.durationMs ? t.durationMs / 1000 : 0};
    if (t.source === 'navidrome') return {...base, id: t.id, coverArt: t.id};
    const path = t.source === 'youtube' ? 'preview' : 'external';
    return {...base, id: `${t.source}|${t.id}`, _previewUrl: `/api/${path}/${encodeURIComponent(t.id)}`,
      _musicTrack: {source: t.source, source_id: t.id, title: t.title, artist: t.artist, album: t.album || '',
        duration: base.duration || null}};
  }

  const detailed = track => tracks.get(trackKey(track)) || fallback(track);

  function feed(input) {
    if (closed) return {actions: [], revision: snapshot.revision};
    const out = JSON.parse(core.handle(JSON.stringify(input)));
    const before = snapshot.revision;
    snapshot = JSON.parse(core.snapshot());
    for (const action of out.actions) run(action);
    if (snapshot.revision !== before) persistSoon(0);
    onChange(view());
    return out;
  }

  function run(action) {
    switch (action.type) {
      case 'load': {
        const k = trackKey(action.track);
        heard.push(k); if (heard.length > 300) heard.shift();
        previewStatus = 'loading';
        const entry = snapshot.entries.find(e => e.entryId === action.entryId);
        const track = entry ? ui(entry) : fallback(action.track);
        onLoad(track, action);
        engine.load({...action, track});
        break;
      }
      case 'preview':
        previewStatus = 'loading';
        engine.preview({...action, track: detailed(action.track)});
        break;
      case 'preload': case 'cancelPreload': break; // No gapless switching in a browser: never asked for.
      case 'play': engine.play(action.loadId); break;
      case 'pause': engine.pause(action.loadId); break;
      case 'seek': engine.seek(action.loadId, action.positionMs); break;
      case 'stop': engine.stop(); break;
      case 'requestSuggestions': void answer(action.request); break;
      case 'reportSkips': onSkips(action.skipped.map(id => snapshot.entries.find(e => e.entryId === id))
        .filter(Boolean).map(e => ({...e, track: ui(e)}))); break;
      case 'nowPlaying': onNowPlaying(detailed(action.track)); break;
      case 'reportListen': {
        const l = action.listen;
        // The time of day it began, counted back from now: right even if the clock was corrected meanwhile.
        const ago = Math.max(now() - l.startedAtMs, l.listenedMs);
        onListen({id: l.id, startedAt: Math.floor((today() - ago) / 1000), seconds: l.listenedMs / 1000,
          duration: l.durationMs ? l.durationMs / 1000 : null}, detailed(l.track));
        persist(); // A reload must not count it again.
        break;
      }
    }
  }

  async function answer(request) {
    let items = [];
    try {
      items = await suggest(request, {queued: snapshot.entries.map(e => trackKey(e.track)), heard: [...heard],
        last: tracks.get(trackKey(request.seeds.at(-1) || {}))}) || [];
    } catch { /* Any failure: an empty batch, the queue simply ends as in 0.X. */ }
    if (closed) return;
    const candidates = [];
    for (const item of items) {
      const track = coreTrack(item);
      if (!track) continue;
      tracks.set(trackKey(track), item);
      candidates.push({candidateId: `${request.requestId}:${candidates.length}`, track, availability: 'candidate'});
    }
    feed({input: 'suggestions', atMs: now(), batch: {version: CONTRACT_VERSION, requestId: request.requestId,
      account: request.account, queueGeneration: request.queueGeneration, ...(request.context ? {context: request.context} : {}),
      candidates}});
  }

  function persistSoon(delay = 5000) {
    if (!storage || saveTimer) return;
    saveTimer = schedule(() => { saveTimer = 0; persist(); }, delay);
  }

  function persist() {
    if (!storage || closed) return;
    unschedule(saveTimer); saveTimer = 0;
    try {
      const saved = JSON.parse(core.save());
      const keep = {};
      for (const e of saved.snapshot.entries) {
        const k = trackKey(e.track), t = tracks.get(k);
        if (t) keep[k] = t;
      }
      storage.setItem(key, JSON.stringify({core: saved, tracks: keep}));
      savedRevision = snapshot.revision;
    } catch { onStorageError(); }
  }

  function command(type, fields = {}, origin = 'ui') {
    const before = new Set(snapshot.entries.map(e => e.entryId));
    const envelope = {version: CONTRACT_VERSION, sessionId: snapshot.sessionId, commandId: `c${++commandSeq}-${now()}`,
      origin, atMs: now(), type, ...fields, ...(EDITS.has(type) ? {baseRevision: snapshot.revision} : {})};
    const out = feed({input: 'command', envelope});
    if (type === 'next' || type === 'previous' || type === 'skipTo') {
      unschedule(tick);
      tick = schedule(() => feed({input: 'tick', atMs: now()}), SETTLE_MS);
    }
    const added = snapshot.entries.filter(e => !before.has(e.entryId)).map(e => e.entryId);
    return {ack: out.ack, added};
  }

  /** Register what the interface knows of a track, then its contract form. */
  function known(track) {
    const t = coreTrack(track);
    if (t) tracks.set(trackKey(t), track);
    return t;
  }

  return {
    view,
    get snapshot() { return snapshot; },
    command,
    known,
    entryAt: index => snapshot.entries[index]?.entryId ?? null,
    replace(list, startIndex, {context = null, play = true, positionMs = 0} = {}) {
      const coreTracks = list.map(known);
      if (coreTracks.some(t => !t)) return null;
      return command('replaceQueue', {tracks: coreTracks, startIndex, positionMs, play, ...(context ? {context} : {})});
    },
    /** The audio engine confirms what happened, always naming its load. */
    player(event) {
      const out = feed({input: 'player', envelope: {version: CONTRACT_VERSION, sessionId: snapshot.sessionId, atMs: now(), ...event}});
      if (event.type === 'progress' && snapshot.playWhenReady) persistSoon();
      if (event.type === 'paused') persist();
      return out;
    },
    /**
     * The connection came or went. Without it the queue goes on with the library songs in `kept`. A browser keeps
     * none: it waits at its place.
     */
    device(online, kept = []) {
      feed({input: 'device', online, available: online ? [] : kept.map(id => ({source: 'navidrome', id})), atMs: now()});
    },
    /** What the audio of a preview is doing: the adapter keeps it, Core only knows a preview is on. */
    setPreviewStatus(status) {
      if (previewStatus === status) return;
      previewStatus = status;
      onChange(view());
    },
    /** The interface changed a track's details (a like): every entry of it shows the change. */
    update(track) {
      const t = coreTrack(track);
      if (!t) return;
      tracks.set(trackKey(t), track);
      onChange(view());
    },
    persist,
    get savedRevision() { return savedRevision; },
    close({forget = false} = {}) {
      if (!forget) persist();
      closed = true;
      unschedule(tick); unschedule(saveTimer);
      if (forget && storage) try { storage.removeItem(key); } catch { /* nothing saved */ }
      core.free?.();
    },
  };
}

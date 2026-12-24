// The browser's player adapter (#68): carries out Core's actions on one HTMLAudioElement and
// reports what the element really did, always naming the load it belongs to. It never chooses a
// song; it only keeps 0.X's behaviour inside one load: a preview plays ten seconds from the middle
// of the song and then waits, paused, for Repeat or Back (Core ends it only with Back); a dropped
// connection reconnects at the same second.

const CODES = {2: 'networkUnavailable', 3: 'decodeFailed', 4: 'sourceUnavailable'};

export function createAudioEngine(audio, {
  sourceUrl, report, schedule = setTimeout, unschedule = clearTimeout, recoveryDelays = [1500, 4000],
  otherUrl = () => null, onLoad = () => {}, onAutoplayBlocked = () => {}, onReconnecting = () => {}, onFailed = () => {},
  onPreview = () => {},
} = {}) {
  let current = null; // {loadId, preview, end, done}
  let settling = false; // Between a new source and its first data: the element's own pauses are not the person's.
  const recovery = {attempts: 0, timer: 0, at: 0};
  let previewTimer = 0;

  const ms = seconds => Math.max(0, Math.round((Number.isFinite(seconds) ? seconds : 0) * 1000));
  const emit = (type, extra = {}) => current && report({type, loadId: current.loadId, ...extra});
  const position = () => ms(audio.currentTime);

  function reset() {
    unschedule(recovery.timer); recovery.attempts = 0;
    unschedule(previewTimer);
  }

  function start(load, url, {positionMs = 0, play = true, ready = null} = {}) {
    reset();
    current = load; settling = true;
    load.again = other => { load.url = other; start(load, other, {positionMs, play, ready}); };
    const mine = load.loadId;
    const atMetadata = () => {
      if (current?.loadId !== mine) return;
      if (ready) ready();
      else if (positionMs > 0) {
        try { audio.currentTime = Math.min(positionMs / 1000, Math.max(0, (audio.duration || Infinity) - 1)); } catch { /* not seekable yet */ }
      }
    };
    audio.addEventListener('loadedmetadata', atMetadata, {once: true});
    if (!play || ready) audio.pause(); // A new source starts paused until asked (the element's own load does the same).
    audio.src = url;
    if (play && !ready) {
      audio.play().catch(error => {
        // Only the browser's own refusal: a copy that fails arrives as an `error` of the element.
        if (current?.loadId !== mine || error?.name !== 'NotAllowedError') return;
        settling = false;
        onAutoplayBlocked();
        emit('paused', {positionMs: position()});
      });
    } else audio.load();
  }

  function onPreviewTick() {
    if (!current?.preview || current.done || audio.currentTime < current.end) return;
    current.done = true;
    unschedule(previewTimer);
    audio.pause();
  }

  const listeners = {
    loadedmetadata() {
      settling = false;
      if (current) current.started = true;
      emit('ready', Number.isFinite(audio.duration) ? {durationMs: ms(audio.duration)} : {});
    },
    playing() {
      settling = false;
      if (current?.preview) {
        onPreview('playing');
        unschedule(previewTimer);
        previewTimer = schedule(onPreviewTick, Math.max(0, current.end - audio.currentTime) * 1000);
        return;
      }
      emit('playing', {positionMs: position()});
    },
    waiting() {
      unschedule(previewTimer);
      if (current?.preview) onPreview('loading');
      else emit('buffering', {positionMs: position()});
    },
    pause() {
      unschedule(recovery.timer); // Pausing (or unplugging headphones) wins over a pending reconnection.
      unschedule(previewTimer);
      // A paused preview stays on screen with Repeat and Back: Core hears of it only with Back.
      if (current?.preview) { onPreview('paused'); return; }
      if (settling || audio.ended) return;
      emit('paused', {positionMs: position()});
    },
    timeupdate() {
      if (recovery.attempts && audio.currentTime - recovery.at > 30) recovery.attempts = 0;
      if (current?.preview) onPreviewTick();
      else emit('progress', {positionMs: position()});
    },
    ended() {
      if (current?.preview) { current.done = true; onPreview('paused'); return; }
      emit('ended');
    },
    error() {
      if (!current || !audio.error || audio.error.code === 1) return;
      const lost = audio.error.code === 2; // The transfer broke; the song itself may be fine.
      // The server cannot give this copy now: another one, only before anything of this one was read.
      if (!lost && !current.started) {
        const other = otherUrl(current.track, current.url);
        if (other) { current.again(other); return; }
      }
      const delays = typeof recoveryDelays === 'function' ? recoveryDelays() : recoveryDelays;
      if (lost && !current.preview && recovery.attempts < delays.length) {
        const mine = current.loadId, at = audio.currentTime;
        recovery.at = at;
        if (!recovery.attempts) onReconnecting();
        emit('buffering', {positionMs: position()});
        recovery.timer = schedule(() => {
          if (current?.loadId !== mine) return;
          settling = true;
          if (at > 0) audio.addEventListener('loadedmetadata', () => {
            if (current?.loadId === mine) try { audio.currentTime = at; } catch { /* not seekable */ }
          }, {once: true});
          audio.src = current.url;
          audio.play().catch(() => {});
        }, delays[recovery.attempts++]);
        return;
      }
      onFailed(lost);
      // Reconnection was already tried here: Core moves on instead of loading the same source again.
      emit('error', {code: CODES[audio.error.code] || 'sourceUnavailable', retryable: false});
    },
  };
  for (const [name, fn] of Object.entries(listeners)) audio.addEventListener(name, fn);

  return {
    load(action) {
      const url = sourceUrl(action.track, action.positionMs > 0);
      onLoad(action);
      start({loadId: action.loadId, url, track: action.track, preview: false}, url, {positionMs: action.positionMs, play: action.play});
    },
    /** A short audition from the middle of the song, as 0.X: ten seconds around half its length. */
    preview(action) {
      const url = sourceUrl(action.track);
      onLoad(action);
      const load = {loadId: action.loadId, url, track: action.track, preview: true, end: action.limitMs / 1000, done: false};
      start(load, url, {ready() {
        if (current !== load) return;
        const duration = Number.isFinite(audio.duration) ? audio.duration : action.track.duration;
        const middle = duration > 10 ? Math.max(0, duration / 2 - 5) : 0;
        load.end = Math.min(duration || action.limitMs / 1000, middle + action.limitMs / 1000);
        try { audio.currentTime = middle; } catch { load.end = action.limitMs / 1000; onPreview('fromStart'); }
        if (load.cancelled) return;
        audio.play().catch(() => { if (current === load) onPreview('paused'); });
      }});
    },
    /** Pause the preview where it is; a preview still loading does not start when it arrives. */
    pausePreview() {
      if (!current?.preview) return;
      current.cancelled = true;
      unschedule(previewTimer);
      audio.pause();
      onPreview('paused');
    },
    play(loadId) { if (current?.loadId === loadId) audio.play().catch(() => {}); },
    pause(loadId) { if (current?.loadId === loadId) audio.pause(); },
    seek(loadId, positionMs) {
      if (current?.loadId !== loadId) return;
      try { audio.currentTime = positionMs / 1000; } catch { /* not seekable yet */ }
    },
    /** Tells Core the second the song is at now (it hears progress a few times a second). */
    sync() {
      if (current && !current.preview) emit('progress', {positionMs: position()});
    },
    stop() {
      reset();
      current = null;
      audio.pause();
      audio.removeAttribute('src');
      audio.load(); // Release the active HTTP stream, not merely pause decoding.
    },
    destroy() {
      reset();
      for (const [name, fn] of Object.entries(listeners)) audio.removeEventListener(name, fn);
    },
  };
}

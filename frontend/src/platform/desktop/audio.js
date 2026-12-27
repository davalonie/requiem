// The audio element of the computer app: what the page's player uses of an HTMLAudioElement, played by libmpv
// (src-tauri/src/desktop/audio.rs). The player and Requiem Core do not know the difference.

/**
 * @param {(order: string, data?: object) => Promise<any>} ask  An order to the app.
 * @param {(heard: (event: object) => void) => any} listen      What the app tells of its player.
 */
export function createDesktopAudio(ask, listen, {now = () => performance.now(), later = fn => setTimeout(fn, 0)} = {}) {
  // Above those of a page that was here before this one.
  let load = Date.now();
  let orders = Promise.resolve();
  let url = '', paused = true, ready = false, waiting = false, seeking = false, ended = false;
  let duration = NaN, at = 0, since = 0, level = 1, muted = false, error = null;

  /** One after another: the app must not hear a pause before the play it follows. */
  const send = (order, data) => { orders = orders.then(() => ask(order, data)).catch(() => {}); return orders; };
  const moving = () => ready && !paused && !waiting && !seeking && !ended;
  const time = () => moving() ? Math.min(at + (now() - since) / 1000, duration || Infinity) : at;
  const settle = seconds => { at = seconds; since = now(); };
  const setVolume = () => void send('audio_volume', {level: muted ? 0 : level});

  function open(address) {
    load += 1; url = address;
    paused = true; ready = waiting = seeking = ended = false;
    duration = NaN; error = null; settle(0);
    const mine = load;
    orders = orders.then(() => ask('audio_load', {load: mine, path: address})).catch(() => fail(mine, 4));
  }
  function fail(mine, code) {
    if (mine !== load) return;
    settle(time()); ready = false; error = {code};
    audio.tell('error');
  }

  const audio = Object.assign(new EventTarget(), {
    preload: 'metadata', playbackRate: 1,
    tell(...names) { for (const name of names) audio.dispatchEvent(new Event(name)); },
    /** Every format libmpv brings, and the data-saving copy among them. */
    canPlayType: () => 'probably',
    /** Setting `src` already loads. Without one, this lets go of the song. */
    load() { if (!url) { ready = false; settle(0); void send('audio_stop'); } },
    removeAttribute(name) { if (name === 'src') { load += 1; url = ''; paused = true; duration = NaN; } },
    async play() {
      if (!url) throw new DOMException('no source', 'NotSupportedError');
      if (ended) open(url);
      if (!paused) return;
      settle(time());
      paused = false;
      later(() => audio.tell('play'));
      if (!ready) return; // It starts when it is open, at the second chosen by then.
      void send('audio_play', {load});
      if (!waiting && !seeking) later(() => { if (!paused) audio.tell('playing'); });
    },
    pause() {
      if (paused) return;
      settle(time());
      paused = true;
      void send('audio_pause', {load});
      later(() => audio.tell('timeupdate', 'pause'));
    },
  });
  Object.defineProperties(audio, {
    src: {get: () => url, set: open},
    paused: {get: () => paused},
    ended: {get: () => ended},
    error: {get: () => error},
    duration: {get: () => duration},
    currentTime: {get: time, set(seconds) {
      settle(Math.max(0, seconds));
      if (!ready) return;
      seeking = true;
      const mine = load;
      orders = orders.then(() => ask('audio_seek', {load: mine, position: seconds})).catch(() => { if (mine === load) seeking = false; });
    }},
    volume: {get: () => level, set(value) { level = value; setVolume(); }},
    muted: {get: () => muted, set(value) { muted = value; setVolume(); }},
  });

  const heard = {
    ready(e) {
      ready = true; duration = e.duration ?? Infinity; since = now();
      audio.tell('durationchange', 'loadedmetadata'); // Whoever hears this may choose the second to start at.
      if (!paused) void send('audio_play', {load});
    },
    positioned(e) {
      const sought = seeking;
      seeking = waiting = false; settle(e.position);
      if (sought) audio.tell('seeked');
      audio.tell('timeupdate');
      if (!paused) audio.tell('playing');
    },
    tick(e) { if (seeking || paused) return; settle(e.position); audio.tell('timeupdate'); },
    waiting(e) {
      if (waiting === e.waiting || paused) return;
      settle(time()); waiting = e.waiting;
      audio.tell(waiting ? 'waiting' : 'playing');
    },
    ended() {
      ended = true; paused = true; settle(duration || at);
      audio.tell('timeupdate', 'pause', 'ended');
    },
    failed(e) { fail(e.load, e.code); },
  };
  listen(event => { if (event.load === load) heard[event.type]?.(event); });
  void send('audio_stop'); // What a page before this one left playing.
  return audio;
}

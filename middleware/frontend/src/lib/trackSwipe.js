// The sideways swipe that changes song in the app (ui/player/TrackSwipe.kt): what is under the
// finger follows it, and letting go changes song when it was pulled 30 % of the width or flung at
// 900 dp/s towards that side; otherwise it goes straight back. A vertical move is left to the page.
// The offset is published as the CSS variable --track-swipe on the node; each screen decides what
// moves with it (the mini player moves its row, the full player its cover). While dragging, a
// `trackpeek` event says which way (1 next, -1 previous, 0 none) so the screen can draw the song
// coming in (#16). A swipe that changes song stays on it (the node has the class track-settling)
// until `key` (the current song) changes.
import {get} from 'svelte/store';
import {nativeSteps} from './stores/nativePlayback.js';
import {swipeTrack} from './stores/playerStore.js';
import {mobile} from './native.js';

const SLOP = 8, MINIMUM = 10, FLING = 900, SHARE = .3;

/** Port of swipeStep(): 1 next, -1 previous, 0 nothing. Velocity in px/s, positive to the right. */
export function swipeStep(offset, width, velocity, fling, minimum, previous, next) {
  if (width <= 0 || Math.abs(offset) < minimum) return 0;
  if (Math.abs(offset) / width < SHARE && (Math.abs(velocity) < fling || velocity * offset <= 0)) return 0;
  if (offset < 0 && next) return 1;
  if (offset > 0 && previous) return -1;
  return 0;
}

export function trackSwipe(node, options = {}) {
  let start = null, dragging = false, offset = 0, samples = [], suppressUntil = 0, peeking = 0, settling = null;
  const show = value => { offset = value; node.style.setProperty('--track-swipe', value + 'px'); };
  const peek = step => { if (step !== peeking) { peeking = step; node.dispatchEvent(new CustomEvent('trackpeek', {detail: step})); } };
  const settle = () => { clearTimeout(settling); settling = null; node.classList.remove('track-settling'); show(0); peek(0); };
  function down(e) {
    if (options.enabled === false || e.pointerType === 'mouse' || !e.isPrimary || settling) return;
    start = {x: e.clientX, y: e.clientY, id: e.pointerId};
    dragging = false;
    samples = [{x: e.clientX, t: e.timeStamp}];
  }
  function move(e) {
    if (!start || e.pointerId !== start.id) return;
    const dx = e.clientX - start.x, dy = e.clientY - start.y;
    if (!dragging) {
      if (Math.abs(dy) > SLOP && Math.abs(dy) >= Math.abs(dx)) { start = null; return; }
      if (Math.abs(dx) <= SLOP) return;
      dragging = true;
      node.setPointerCapture?.(e.pointerId);
    }
    const width = node.offsetWidth;
    show(Math.max(-width, Math.min(width, dx)));
    peek(offset < 0 ? 1 : offset > 0 ? -1 : 0);
    samples.push({x: e.clientX, t: e.timeStamp});
    while (samples.length > 2 && e.timeStamp - samples[0].t > 100) samples.shift();
  }
  function up(e) {
    if (!start || e.pointerId !== start.id) return;
    start = null;
    if (!dragging) return;
    dragging = false;
    suppressUntil = performance.now() + 400;
    const first = samples[0], last = samples[samples.length - 1];
    const velocity = last.t > first.t ? (last.x - first.x) / (last.t - first.t) * 1000 : 0;
    // Without the native player (the web on a phone) the queue itself decides, as before.
    const steps = mobile ? get(nativeSteps) : {previous: true, next: true};
    const step = swipeStep(offset, node.offsetWidth, velocity, FLING, MINIMUM, steps.previous, steps.next);
    if (!step) return settle();
    // The incoming song takes the whole place until the player has changed to it (or gave up).
    peek(step);
    node.classList.add('track-settling');
    show(-step * node.offsetWidth);
    settling = setTimeout(settle, 1500);
    swipeTrack(step);
  }
  function cancel() { start = null; dragging = false; settle(); }
  // The tap that ends a swipe must not open the player or press a button.
  function click(e) { if (performance.now() < suppressUntil) { e.preventDefault(); e.stopImmediatePropagation(); } }
  node.addEventListener('pointerdown', down);
  node.addEventListener('pointermove', move);
  node.addEventListener('pointerup', up);
  node.addEventListener('pointercancel', cancel);
  node.addEventListener('click', click, true);
  return {
    update(next) {
      const changed = (next?.key ?? null) !== (options?.key ?? null);
      options = next || {};
      if (changed && settling) settle();
    },
    destroy() {
      clearTimeout(settling);
      node.removeEventListener('pointerdown', down);
      node.removeEventListener('pointermove', move);
      node.removeEventListener('pointerup', up);
      node.removeEventListener('pointercancel', cancel);
      node.removeEventListener('click', click, true);
    },
  };
}

import {fmtTime} from './util.js';

// The progress bar as a keyboard slider: arrows move 5 s, Page Up / Page Down 10 % of the song,
// Home and End go to the start and the end. Every jump stays within 0 and the duration.
export const SEEK_STEP = 5;

export function seekTarget(key, currentTime, duration) {
  if (!duration || !isFinite(duration)) return null;
  const now = Math.min(Math.max(currentTime || 0, 0), duration);
  const page = duration / 10;
  const target = {
    ArrowRight: now + SEEK_STEP, ArrowUp: now + SEEK_STEP,
    ArrowLeft: now - SEEK_STEP, ArrowDown: now - SEEK_STEP,
    PageUp: now + page, PageDown: now - page,
    Home: 0, End: duration,
  }[key];
  return target === undefined ? null : Math.min(Math.max(target, 0), duration);
}

// What a screen reader says for the slider: «1:05 de 3:40».
export function seekValueText(currentTime, duration) {
  return `${fmtTime(currentTime)} de ${fmtTime(duration)}`;
}

// The keydown of the bar: moves the song through seek(fraction) and keeps the key from scrolling the page.
export function seekKeydown(event, {currentTime, duration}, seek) {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const target = seekTarget(event.key, currentTime, duration);
  if (target === null) return;
  event.preventDefault();
  seek(target / duration);
}

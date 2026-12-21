import {writable} from 'svelte/store';

// Requiem's own volume in the browser: it changes only the <audio> element, never the system or other apps.
// `last` is the level the speaker button gives back after the slider was taken down to 0.
export const VOLUME_KEY = 'requiem:volume';
const DEFAULT = {level: 1, muted: false, last: 1};
const clamp = value => Math.min(1, Math.max(0, Math.round(Number(value) * 100) / 100));

export function parseVolume(raw) {
  try {
    const saved = JSON.parse(raw);
    const level = clamp(saved?.level);
    if (!Number.isFinite(level)) return {...DEFAULT};
    const last = clamp(saved.last);
    return {level, muted: saved.muted === true, last: last > 0 ? last : (level > 0 ? level : 1)};
  } catch { return {...DEFAULT}; }
}

export function setLevel(state, value) {
  const level = clamp(value);
  if (!Number.isFinite(level)) return state;
  return {level, muted: false, last: level > 0 ? level : state.last};
}

export function toggleMute(state) {
  if (state.muted) return {...state, muted: false};
  if (state.level === 0) return {level: state.last || 1, muted: false, last: state.last || 1};
  return {...state, muted: true};
}

export const silent = state => state.muted || state.level === 0;
export const shownLevel = state => silent(state) ? 0 : Math.round(state.level * 100);
export const volumeIcon = state => silent(state) ? 'ph-speaker-x' : state.level < 0.5 ? 'ph-speaker-low' : 'ph-speaker-high';

export const volume = writable({...DEFAULT});

// Applies the saved level to the player and keeps it, and the preference, in step from then on.
export function bindVolume(audio, storage) {
  let raw = null;
  try { raw = storage?.getItem(VOLUME_KEY) ?? null; } catch { /* no storage: the default level */ }
  volume.set(parseVolume(raw));
  return volume.subscribe(state => {
    audio.volume = state.level;
    audio.muted = state.muted;
    try { storage?.setItem(VOLUME_KEY, JSON.stringify(state)); } catch { /* the level still applies */ }
  });
}

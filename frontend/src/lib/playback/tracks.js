// The interface's tracks in the contract's form (crates/requiem-contract): identity and what a
// queue shows. Everything else of a track (art, likes, the list it came from) stays in the host.
import { fromQueueTrack } from '../homelab.js';

export const CONTRACT_VERSION = 1;
const SOURCES = new Set(['navidrome', 'youtube', 'authorized_http']);

/** The contract track of a queue track, or null when it names no playable source. */
export function coreTrack(track) {
  if (!track) return null;
  const m = fromQueueTrack(track);
  if (!SOURCES.has(m.source) || !m.source_id) return null;
  const seconds = Number(m.duration);
  return {source: m.source, id: String(m.source_id), title: m.title || 'Unknown', artist: m.artist || 'Unknown',
    ...(m.album ? {album: m.album} : {}), ...(seconds > 0 ? {durationMs: Math.round(seconds * 1000)} : {})};
}

export const trackKey = t => `${t.source}:${t.id}`;

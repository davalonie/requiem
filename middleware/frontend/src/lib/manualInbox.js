import {call} from './api.js';
import {tr} from './i18n.js';

export const MAX_MANUAL_AUDIO_BYTES = 64 * 1024 * 1024;

export function validateManualAudio(file) {
  if (!file || !/\.mp3$/i.test(file.name || '')) throw new Error(tr('inbox.mp3Only'));
  if (!Number.isFinite(file.size) || file.size <= 0) throw new Error(tr('inbox.empty'));
  if (file.size > MAX_MANUAL_AUDIO_BYTES) throw new Error(tr('inbox.tooBig'));
}

export function manualInboxError(error) {
  if ([401, 403, 404, 409, 413, 415, 422, 429, 507].includes(error?.status)) return tr(`inbox.${error.status}`);
  if (error?.name === 'AbortError') return tr('inbox.timeout');
  // Never display an upstream error body, path, URL or credential here.
  return tr('inbox.failed');
}

export function pendingAudioLabel(item) {
  if (item.status !== 'saved') return tr('inbox.needsMp3');
  return tr(item.songId ? 'inbox.saved' : 'inbox.indexing');
}

export const loadManualInbox = opts => call('/api/manual-inbox', opts);
export const deleteManualPending = (item, opts = {}) => call(`/api/manual-inbox/${encodeURIComponent(item.id)}`, {
  ...opts, method: 'DELETE', body: JSON.stringify({revision: item.revision}),
});
export const refreshManualPending = (item, opts = {}) => call(`/api/manual-inbox/${encodeURIComponent(item.id)}/refresh`, {
  ...opts, method: 'POST', body: JSON.stringify({revision: item.revision}),
});
export function uploadManualAudio(item, file, opts = {}) {
  validateManualAudio(file);
  // File/Blob goes directly to fetch. No base64, JSON wrapping or extra copy of
  // the complete audio in memory; authentication remains in the existing call.
  return call(`/api/manual-inbox/${encodeURIComponent(item.id)}/upload`, {
    ...opts, method: 'POST', headers: {'Content-Type': 'audio/mpeg', 'X-Item-Revision': String(item.revision)}, body: file,
  });
}

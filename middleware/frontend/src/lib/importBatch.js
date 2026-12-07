import {call} from './api.js';
import {tr} from './i18n.js';

export const MAX_ZIP_BYTES = 8 * 1024 * 1024;

export function validateArchive(file) {
  if (!file || !/\.zip$/i.test(file.name || '')) throw new Error(tr('batch.zipOnly'));
  if (!Number.isFinite(file.size) || file.size <= 0) throw new Error(tr('batch.empty'));
  if (file.size > MAX_ZIP_BYTES) throw new Error(tr('batch.tooBig'));
}

export function batchError(error) {
  if ([401, 404, 409, 413, 422].includes(error?.status)) return tr(`batch.${error.status}`);
  return error?.message || tr('batch.failed');
}

const NOTES = ['unreadable', 'too_large', 'empty', 'resource_limit'];
export const noteLabel = note => NOTES.includes(note) ? tr(`batch.note.${note}`) : '';
export const importable = playlist => playlist.total > 0 && !['unreadable', 'too_large', 'empty'].includes(playlist.note);

/** What one row of a started batch shows, from the queue state and its own import. */
export function playlistProgress(playlist) {
  const job = playlist.import;
  if (playlist.state === 'skipped') return {label: tr('batch.skipped'), tone: 'muted'};
  if (playlist.state === 'waiting') return {label: tr('batch.waiting'), tone: 'muted'};
  if (playlist.state === 'failed') return {label: tr('batch.failedStart'), tone: 'error'};
  if (!job) return {label: tr('batch.historyGone'), tone: 'muted'};
  if (job.status === 'running') return {label: tr('batch.importing', {current: job.current, total: job.total}), tone: 'active'};
  if (job.status === 'done') return job.review
    ? {label: tr('batch.importedReview', {count: job.review}), tone: 'review'}
    : {label: tr('batch.imported'), tone: 'done'};
  return {label: job.review ? tr('batch.stoppedReview', {count: job.review}) : tr('batch.stopped'), tone: 'review'};
}

const REASONS = ['user', 'busy', 'session', 'interrupted'];
export const pauseReason = reason => tr(REASONS.includes(reason) ? `batch.reason.${reason}` : 'batch.paused');

export const loadBatch = opts => call('/api/import-batch', opts);
export const batchStatus = (id, opts) => call(`/api/import-batch/${encodeURIComponent(id)}`, opts);
export const loadConfig = opts => call('/api/import-batch/config', opts);
export const saveConfig = clientId => call('/api/import-batch/config', {method: 'PUT', body: JSON.stringify({clientId})});
export const startBatch = (id, selected, names) => call(`/api/import-batch/${encodeURIComponent(id)}/start`, {
  method: 'POST', body: JSON.stringify({selected, names}),
});
export const resumeBatch = id => call(`/api/import-batch/${encodeURIComponent(id)}/resume`, {method: 'POST'});
export const removeFromBatch = (id, index) => call(`/api/import-batch/${encodeURIComponent(id)}/remove`, {method: 'POST', body: JSON.stringify({index})});
export const pauseBatch = id => call(`/api/import-batch/${encodeURIComponent(id)}/pause`, {method: 'POST'});
export const forgetBatch = id => call(`/api/import-batch/${encodeURIComponent(id)}`, {method: 'DELETE'});
export const proposeFromSpotify = playlists => call('/api/import-batch/spotify', {method: 'POST', body: JSON.stringify({playlists})});
export function proposeFromArchive(file) {
  validateArchive(file);
  // The archive goes to fetch as it is: no base64 or second copy in memory.
  return call('/api/import-batch/zip', {method: 'POST', headers: {'Content-Type': 'application/zip'}, body: file});
}

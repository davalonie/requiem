// How a download to the phone goes, in one place: the button of a playlist or an album, the list of downloads and the
// mark of each song say the same. «Done» is only said when every song is whole on the phone.

/** `row`: a collection of `mobile.downloads()`, or nothing. → {state, icon, key, values} (`key`: its words). */
export function downloadState(row) {
  if (!row) return {state: 'none', icon: 'ph ph-arrow-circle-down', key: null, values: {}};
  const values = {done: row.done, total: row.total, count: row.failed};
  if (row.running) {
    const key = row.waiting === 'wifi' ? 'offline.waitWifi' : row.waiting === 'network' ? 'offline.waitNetwork' : 'offline.running';
    return {state: row.waiting ? 'waiting' : 'running', icon: row.waiting ? 'ph ph-clock-countdown' : 'ph ph-arrow-circle-down', key, values};
  }
  if (row.failed || row.done < row.total) {
    return {state: 'failed', icon: 'ph ph-warning-circle', key: row.noRoom ? 'offline.noRoom' : 'offline.errors', values: {...values, count: row.total - row.done}};
  }
  return {state: 'done', icon: 'ph-fill ph-check-circle', key: 'offline.onPhone', values};
}

const DONE = {icon: 'ph-fill ph-check-circle', key: 'tracks.onPhone', tone: 'text-requiem-accent'};
const COMING = {icon: 'ph ph-arrow-circle-down', key: 'tracks.downloadingNow', tone: 'text-requiem-muted'};
const FAILED = {icon: 'ph ph-warning-circle', key: 'tracks.notDownloaded', tone: 'text-red-300'};
/** The mark of a song's row, from OfflineSongState; nothing when it is not among the downloads. */
export const songMark = state => ({DOWNLOADED: DONE, IN_COLLECTION: DONE, DOWNLOADING: COMING, COLLECTION_DOWNLOADING: COMING,
  FAILED, COLLECTION_FAILED: FAILED})[state] || null;

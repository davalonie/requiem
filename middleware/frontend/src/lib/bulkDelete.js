// Deleting several selected songs from the library: every request is kept apart, so the screen can say
// how many went and keep the ones that failed selected, by id, for a retry.

import {tr} from './i18n.js';

const songs = n => tr('common.songs', {count: n});
const quoted = list => {
  const names = list.slice(0, 3).map(s => `«${s.title ?? tr('bulk.untitled')}»`);
  const more = list.length - names.length;
  return names.join(', ') + (more > 0 ? tr('bulk.more', {count: more}) : '');
};

export function deleteConfirm(n) {
  return tr('bulk.confirm', {count: n});
}

// One request after another, as before; a song selected twice (a list can repeat it) is deleted once.
export async function deleteEach(list, remove) {
  const deleted = [], failed = [], seen = new Set();
  for (const song of list) {
    if (seen.has(song.id)) continue;
    seen.add(song.id);
    try { await remove(song.id); deleted.push(song); }
    catch (error) { failed.push({song, message: error?.message || tr('bulk.unknown')}); }
  }
  return {deleted, failed};
}

export function deleteSummary({deleted, failed}) {
  const total = deleted.length + failed.length;
  if (!failed.length) return tr('bulk.done', {count: deleted.length});
  const reasons = [...new Set(failed.map(f => f.message))];
  const reason = reasons.length === 1 ? ` ${reasons[0]}` : '';
  const left = tr('bulk.left', {count: failed.length});
  const head = deleted.length
    ? tr('bulk.partial', {count: deleted.length, total: songs(total), names: quoted(failed.map(f => f.song))})
    : tr(total === 1 ? 'bulk.failedOne' : 'bulk.failedAll', {count: total, names: quoted(failed.map(f => f.song))});
  return `${head}${reason} ${left}`;
}

// Where the pending songs are after the list reloads: by id, whatever their new position.
export function pendingPositions(list, ids) {
  return new Set(list.flatMap((song, i) => ids.has(song.id) ? [i] : []));
}

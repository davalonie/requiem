// Deleting several selected songs from the library: every request is kept apart, so the screen can say
// how many went and keep the ones that failed selected, by id, for a retry.

const songs = n => n === 1 ? '1 canción' : `${n} canciones`;
const quoted = list => {
  const names = list.slice(0, 3).map(s => `«${s.title ?? 'Sin título'}»`);
  const more = list.length - names.length;
  return names.join(', ') + (more > 0 ? ` y ${more} más` : '');
};

export function deleteConfirm(n) {
  return n === 1
    ? '¿Eliminar de la biblioteca el archivo de 1 canción? Se borra del servidor y no se puede deshacer.'
    : `¿Eliminar de la biblioteca los archivos de ${n} canciones? Se borran del servidor y no se puede deshacer.`;
}

// One request after another, as before; a song selected twice (a list can repeat it) is deleted once.
export async function deleteEach(list, remove) {
  const deleted = [], failed = [], seen = new Set();
  for (const song of list) {
    if (seen.has(song.id)) continue;
    seen.add(song.id);
    try { await remove(song.id); deleted.push(song); }
    catch (error) { failed.push({song, message: error?.message || 'Error desconocido.'}); }
  }
  return {deleted, failed};
}

export function deleteSummary({deleted, failed}) {
  const total = deleted.length + failed.length;
  if (!failed.length) return deleted.length === 1 ? 'Se eliminó 1 canción de la biblioteca.' : `Se eliminaron ${songs(deleted.length)} de la biblioteca.`;
  const reasons = [...new Set(failed.map(f => f.message))];
  const reason = reasons.length === 1 ? ` ${reasons[0]}` : '';
  const left = failed.length === 1 ? 'Sigue seleccionada para reintentarlo.' : 'Siguen seleccionadas para reintentarlo.';
  const head = deleted.length
    ? `Se ${deleted.length === 1 ? 'eliminó' : 'eliminaron'} ${deleted.length} de ${songs(total)}. No se pudo eliminar ${quoted(failed.map(f => f.song))}.`
    : `No se pudo eliminar ${total === 1 ? '' : `ninguna de las ${total} canciones: `}${quoted(failed.map(f => f.song))}.`;
  return `${head}${reason} ${left}`;
}

// Where the pending songs are after the list reloads: by id, whatever their new position.
export function pendingPositions(list, ids) {
  return new Set(list.flatMap((song, i) => ids.has(song.id) ? [i] : []));
}

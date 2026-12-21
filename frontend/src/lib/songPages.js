// Reading the library a page at a time: each page is handed over as it arrives, so the first one can be shown and
// played while the rest load. A failed page stops the reading and says where to resume; nothing is lost or repeated.

export const SONG_PAGE = 500;

export async function readPages(fetchPage, {pageSize = SONG_PAGE, from = 0, onPage, alive = () => true} = {}) {
  for (let offset = from; ; offset += pageSize) {
    if (!alive()) return {cancelled: true};
    let batch;
    try { batch = await fetchPage(offset, pageSize); }
    catch (error) { return alive() ? {error, offset} : {cancelled: true}; }
    if (!alive()) return {cancelled: true};
    onPage?.(batch, offset);
    if (batch.length < pageSize) return {done: true};
  }
}

/** The list with the new page added; a song already there (the library changed between pages) is not repeated. */
export function appendUnique(list, batch) {
  const seen = new Set(list.map(song => song.id));
  const added = batch.filter(song => !seen.has(song.id) && seen.add(song.id));
  return added.length ? [...list, ...added] : list;
}

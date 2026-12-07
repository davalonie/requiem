// One card per artist in Buscar. The library (Navidrome) and YouTube Music answer separately; the same artist is
// joined only with evidence: one artist of each source with that name, and a song of this search by that name in
// both, with the same title. A name alone can be two different artists, so without that both cards stay.
const fold = text => (text || '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim();

export function artistCards(localArtists = [], externalArtists = [], localSongs = [], externalSongs = []) {
  const count = (list, name) => list.filter(a => fold(a.name) === name).length;
  const titles = (songs, name, by) => new Set(songs.filter(s => fold(by(s)) === name).map(s => fold(s.title)));
  const joined = new Map();
  for (const local of localArtists) {
    const name = fold(local.name);
    if (!name || count(localArtists, name) !== 1 || count(externalArtists, name) !== 1) continue;
    const mine = titles(localSongs, name, s => s.artist), theirs = titles(externalSongs, name, s => s.channel);
    if ([...mine].some(t => t && theirs.has(t))) joined.set(name, externalArtists.find(a => fold(a.name) === name));
  }
  return [
    ...localArtists.map(local => ({key: 'l' + local.id, name: local.name, local, external: joined.get(fold(local.name)) || null})),
    ...externalArtists.filter(a => ![...joined.values()].includes(a)).map(external => ({key: 'e' + external.channelId, name: external.name, local: null, external})),
  ];
}

/** Every playlist whose name contains the search: Todo shows a few, the Playlists filter shows them all. */
export const matchingPlaylists = (rows, q) => rows.filter(p => fold(p.name).includes(fold(q)));

// What the artist list of Biblioteca shows: the main artists or the collaborators, in an order, or whoever a search
// finds among both.
import {locale} from './i18n.js';

const fold = text => (text || '').normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
const albums = artist => artist.albumCount || 0;
const songs = artist => artist.songCount || 0;
const ORDERS = {name: () => 0, songs: (a, b) => songs(b) - songs(a), albums: (a, b) => albums(b) - albums(a)};

/** How many artists have music of their own and how many only sing on somebody else's (`guest`). */
export function artistGroups(artists) {
  const guests = artists.filter(artist => artist.guest).length;
  return {main: artists.length - guests, guests};
}

/** The orders that mean something for these artists: whoever only sings on somebody else's has no albums. */
export function artistOrders(shown) {
  return !shown.length || shown.some(albums) ? ['name', 'songs', 'albums'] : ['name', 'songs'];
}

/** A search looks at both groups, and inside whole names only: a name is never split on commas, "y" or "&". */
export function shownArtists(artists, {group = 'main', text = '', order = 'name'} = {}) {
  const wanted = fold(text.trim());
  const {main, guests} = artistGroups(artists);
  // With one group there is nothing to choose.
  const both = !main || !guests;
  return artists
    .filter(artist => wanted ? fold(artist.name).includes(wanted) : both || !!artist.guest === (group === 'guests'))
    .sort((a, b) => ORDERS[order](a, b) || a.name.localeCompare(b.name, locale()));
}

import { writable, get } from 'svelte/store';
import {parseAlbumRoute} from '../albumRoute.js';

const LAST_VIEW_KEY = 'requiem:last-view';
const VALID_VIEWS = [...(import.meta.env?.MODE==='capacitor'?['import-review']:[]),'home', 'more', 'search', 'library', 'manual-inbox', 'import-all', 'liked', 'artists', 'playlists', 'jobs', 'settings', 'mixed', 'listening'];
const MORE_VIEWS = new Set(['more','jobs','settings','listening','manual-inbox']);

const saved = localStorage.getItem(LAST_VIEW_KEY) || 'home';
const web = import.meta.env?.MODE !== 'capacitor';
// An album address (reload, a new tab) opens Biblioteca whatever section was last used.
const initial = !web ? 'home' : parseAlbumRoute(location.hash) ? 'library' : saved==='discover'?'home':saved==='mixed'?'library':VALID_VIEWS.includes(saved)?saved:'home';

const { subscribe, set } = writable(initial);

export const currentView = { subscribe };

// Choosing Inicio again from the navigation returns to its top level.
export const homeRoot = writable(0);

export function showView(name) {
  if (!VALID_VIEWS.includes(name)) return;
  if (name === 'home') homeRoot.update(n => n + 1);
  // Leaving Biblioteca drops its album address, so a reload opens the section actually on screen.
  if (web && name !== 'library' && parseAlbumRoute(location.hash)) history.replaceState(history.state, '', location.pathname + location.search);
  localStorage.setItem(LAST_VIEW_KEY, name);
  set(name);
}

export function isMoreView(name) {
  return MORE_VIEWS.has(name);
}

/** Opens Buscar with this text already searched (for example, an artist from the statistics). */
export const searchFor = writable('');
export function openSearch(text) { searchFor.set(text); showView('search'); }

export const libraryArtist = writable(null);
// returnTo: the view to go back to from the artist's page (Estadisticas, or wherever the player was opened).
export function openLibraryArtist(id,name) { libraryArtist.set({id,name,returnTo:get(currentView)}); showView('library'); }

export const externalArtist = writable('');
export function openExternalArtist(id) { externalArtist.set(id); showView('search'); }

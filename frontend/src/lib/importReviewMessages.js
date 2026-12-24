import {tr} from './i18n.js';
export function importErrorMessage(error) {
  const known = ['playlist_missing', 'playlist_service_unavailable', 'index_service_unavailable', 'session_expired', 'permission_denied'];
  if (known.includes(error)) return tr(`importError.${error}`);
  if (String(error).includes('playlist')) return tr('importError.playlistChanged');
  return tr('importError.generic');
}

export function importActionError(error) {
  // Only application-defined validation messages may reach the UI. Never echo
  // arbitrary upstream bodies/URLs, which could contain credentials.
  if (error?.status === 400 && typeof error.detail === 'string') {
    if (error.detail === 'El archivo no contiene canciones') return tr('importError.noSongs');
    if (error.detail === 'No se pudo leer el archivo') return tr('importError.unreadable');
    const line = /^L[ií]nea (\d{1,6}): se esperaba "Artista - T[ií]tulo" o un CSV con cabecera$/.exec(error.detail);
    if (line) return tr('importError.line', {line: line[1]});
  }
  if (error?.status === 429 && error.detail === 'an import is already running for this user') return tr('importError.busyAccount');
  if (error?.status === 429 && error.detail === 'import queue is full') return tr('importError.busyServer');
  return error?.message || tr('importError.tryAgain');
}

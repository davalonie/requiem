// What Ajustes and Descargas say about the server's real answer, instead of assuming it went well.
import {tr} from './i18n.js';

/** The answer of POST /api/rescan: finished only when Navidrome confirmed it. */
export function rescanResult(response) {
  return response?.status === 'done'
    ? {text: tr('scan.done'), ok: true}
    : {text: tr('scan.requested'), ok: true};
}

export function rescanFailure(error) {
  const reason = typeof error?.detail === 'string' ? error.detail : error?.message;
  return `${tr('scan.failed')}${reason ? ` ${reason}` : ''}`;
}

/** A failed first load is not an empty history; a failed refresh keeps what was already shown. */
export function downloadsError(message, loadedBefore) {
  return `${tr(loadedBefore ? 'downloads.refreshFailed' : 'downloads.loadFailed')} ${message}`.trim();
}

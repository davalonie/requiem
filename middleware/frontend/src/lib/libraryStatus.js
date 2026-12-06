// What Ajustes and Descargas say about the server's real answer, instead of assuming it went well.

/** The answer of POST /api/rescan: finished only when Navidrome confirmed it. */
export function rescanResult(response) {
  return response?.status === 'done'
    ? {text: 'Biblioteca escaneada.', ok: true}
    : {text: 'Escaneo solicitado. Navidrome sigue escaneando; las canciones nuevas apareceran al terminar.', ok: true};
}

export function rescanFailure(error) {
  const reason = typeof error?.detail === 'string' ? error.detail : error?.message;
  return `No se pudo escanear la biblioteca.${reason ? ` ${reason}` : ''}`;
}

/** A failed first load is not an empty history; a failed refresh keeps what was already shown. */
export function downloadsError(message, loadedBefore) {
  return `${loadedBefore ? 'No se pudo actualizar la lista de descargas.' : 'No se pudieron cargar las descargas.'} ${message}`.trim();
}

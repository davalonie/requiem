import {writable} from 'svelte/store';

/** The song of YouTube Music that «Descargar a la biblioteca» asks about, as the queue holds it; null when closed. */
export const askedDownload = writable(null);

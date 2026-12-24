// The photo of a library artist that Requiem looks for when the library has none (#51).
import {library} from './api.js';
import {tr} from './i18n.js';

const WAITS = [3000, 6000, 12000, 25000];
// A whole library takes a while: about 25 photos a minute.
const LIST_WAITS = [4000, 8000, 15000, 20000];
const MISSES = 5;
/** The largest image the server takes. */
export const MAX_IMAGE = 8 * 1024 * 1024;

const PROBLEMS = [
  ['not the address', 'artistphoto.notAddress'], ['not of an artist', 'artistphoto.noArtist'],
  ['choose a JPEG', 'artistphoto.notImage'], ['8 MiB', 'playlists.coverTooBig'], ['megapixels', 'artistphoto.tooWide'],
  ['switched off', 'artistphoto.off'], ['did not answer', 'artistphoto.noAnswer']];

/** Why a chosen photo was not taken, for the person who chose it. */
export function photoProblem(error) {
  const why = PROBLEMS.find(([text]) => typeof error?.detail === 'string' && error.detail.includes(text));
  return why ? tr(why[1]) : error?.message || tr('error.service');
}

/** Whose a photo is, as a free licence asks to say, or else where it comes from; '' without a photo of ours. */
export const photoCredit = credit =>
  credit?.page ? [credit.author, credit.license].filter(Boolean).join(' · ') || credit.source || '' : '';

/** Asks for a photo that is being looked for, a few times and more slowly each one. `found` gets the cover and its
 * credit. Returns what stops it, for a page that closes. */
export function awaitPhoto(key, found, ask = library, waits = WAITS) {
  let timer, stopped = false;
  const next = left => {
    if (!left.length || stopped) return;
    timer = setTimeout(async () => {
      const photo = await ask('requiemArtistPhoto', {key}).then(r => r.photo, () => null);
      if (stopped) return;
      if (photo?.coverArt) found(photo);
      else if (photo?.pending) next(left.slice(1));
    }, left[0]);
  };
  if (key) next(waits);
  return () => { stopped = true; clearTimeout(timer); };
}

/** Asks for the photos found since the list was opened (`since`, its `photosSince`) until no more are being looked
 * for. `found` gets the new covers by artist id. Not while the page is hidden. Returns what stops it. */
export function followPhotos(since, found, ask = library, waits = LIST_WAITS, hidden = () => globalThis.document?.hidden) {
  let timer, stopped = false, misses = 0;
  const next = turn => {
    if (stopped) return;
    timer = setTimeout(async () => {
      if (hidden()) return next(turn);
      const news = await ask('requiemArtistPhotos', {since}).then(r => r.photos, () => null);
      if (stopped) return;
      misses = news ? 0 : misses + 1;
      if (news) {
        since = news.mark;
        if (Object.keys(news.found).length) found(news.found);
      }
      if (news ? news.pending : misses < MISSES) next(turn + 1);
    }, waits[Math.min(turn, waits.length - 1)]);
  };
  if (since) next(0);
  return () => { stopped = true; clearTimeout(timer); };
}

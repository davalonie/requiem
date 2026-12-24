// The photo of a library artist that Requiem looks for when the library has none (#51).
import {library} from './api.js';

const WAITS = [3000, 6000, 12000, 25000];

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

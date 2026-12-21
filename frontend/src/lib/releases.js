// «Novedades para ti», as in the app: new and upcoming releases of the artists you listen to (/api/home/releases).
import {call, getSession} from './api.js';
import {refRow} from './lists.js';
import {locale, tr} from './i18n.js';

/** «12 nov» from «2026-11-12». */
export function releaseDay(iso) {
  const [, m, d] = String(iso || '').split('-').map(Number);
  return m && d && m <= 12 ? new Date(2000, m - 1, d).toLocaleDateString(locale(), {day: 'numeric', month: 'short'}).replace('.', '') : '';
}
/** The card's second line: «Artista · Album · Nuevo · 12 nov» or «… · Sale el 3 dic». */
export const releaseType = type => ['Album', 'EP', 'Single'].includes(type) ? tr(`release.${type}`) : type;
export const releaseLine = r => `${r.artist} · ${releaseType(r.type)} · ${tr(r.upcoming ? 'release.out' : 'release.new', {day: releaseDay(r.date)})}`;

export const releaseCover = r => r.hasCover
  ? `/api/home/releases/${encodeURIComponent(r.id)}/cover?account=${encodeURIComponent(getSession()?.userId || '')}` : '';

export const releaseEntry = r => ({type: 'release', id: r.id, title: r.title, description: r.artist, eyebrow: releaseType(r.type),
  variant: 'plain', covers: releaseCover(r) ? [releaseCover(r)] : [], cover: releaseCover(r)});

export const calendar = () => call('/api/home/releases');

const wait = ms => new Promise(r => setTimeout(r, ms));
/** The release's songs; the server may still be finding them, so it is asked again for up to a minute. */
export async function releaseRows(entry, still = () => true) {
  let response = await call(`/api/home/releases/${encodeURIComponent(entry.id)}`);
  for (let i = 0; response.preparing && i < 27 && still(); i++) {
    await wait(i < 3 ? 400 : 2500);
    response = await call(`/api/home/releases/${encodeURIComponent(entry.id)}`);
  }
  return {rows: response.items.map(item => refRow({track: item.track, cover: item.track.source === 'navidrome' ? undefined : entry.cover || undefined}))};
}

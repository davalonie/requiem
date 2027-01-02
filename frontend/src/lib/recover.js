// Songs of YouTube whose file is gone, downloaded again into the same place (#101). The server does the work, slowly
// and also with the app closed (server/src/library/recover.rs); here the person sees what is missing and decides.
import {call} from './api.js';
import {tr, locale} from './i18n.js';

const send = (method, body, path = '/api/recover') => call(path, {method, body: body && JSON.stringify(body)});
const one = id => `/api/recover/${encodeURIComponent(id)}`;
export const loadRecovery = () => call('/api/recover');
export const loadLost = () => call('/api/recover/songs');
export const startRecovery = (leave, empty) => send('POST', {leave, empty});
export const pauseRecovery = () => send('PUT', {on: false});
export const resumeRecovery = () => send('PUT', {on: true});
export const useOther = (id, video) => send('POST', {with: video}, one(id));
export const giveUp = id => send('DELETE', undefined, one(id));

/** Worth saying where the songs are missed, and not only in «Más»: most of them are gone. */
export const mostlyGone = state => state.allowed && state.state === 'idle' && state.missing * 2 > state.total;

/** Chosen from the start: all but those the person perhaps removed, or already left out. */
export const wanted = songs => new Set(songs.filter(s => !s.earlier && !s.left).map(s => s.id));

/** What the chosen songs take: room, and minutes at the server's pace. */
export function cost(songs, chosen, each) {
  const mine = songs.filter(s => chosen.has(s.id));
  return {count: mine.length, bytes: mine.reduce((sum, s) => sum + s.bytes, 0), minutes: Math.ceil(mine.length * each / 60)};
}

export function timeText(minutes) {
  if (minutes < 60) return tr('recover.minutes', {count: Math.max(1, minutes)});
  const hours = Math.round(minutes / 30) / 2;
  return tr('recover.hours', {count: hours});
}

export const sizeText = bytes => {
  const [value, unit] = bytes >= 1e9 ? [bytes / 1e9, 'GB'] : [Math.max(1, bytes / 1e6), 'MB'];
  return `${new Intl.NumberFormat(locale(), {maximumFractionDigits: unit === 'GB' ? 1 : 0}).format(value)} ${unit}`;
};

/** Until when everybody waits, as a clock says it. */
export const clockText = seconds => new Intl.DateTimeFormat(locale(), {hour: '2-digit', minute: '2-digit'}).format(seconds * 1000);

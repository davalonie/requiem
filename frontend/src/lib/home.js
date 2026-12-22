// Inicio's generated lists and choices (#88): their names in the person's language and what the welcome sends.
import {tr} from './i18n.js';

export const MAX_ARTISTS = 10;
export const PROFILES = ['familiar', 'balanced', 'discovery'];
const FIXED = ['daily', 'weekly', 'radar', 'repeat', 'rediscover'];

/** The browser's zone: a new day begins at the person's midnight. */
export const timeZone = () => {
  try { return Intl.DateTimeFormat().resolvedOptions().timeZone || ''; } catch { return ''; }
};

// The server writes «A, B y C» and «A, B, C y mas».
const names = text => text.replace(/ y mas$/, tr('home.andMore')).replace(/ y ([^,]+)$/, (_, last) => tr('home.and', {last}));

/** A list's name, description and the text on its cover, which already says «Mix». The server writes them in
 * Spanish; artist names stay as they are. */
export function listText(list) {
  const [kind, slug] = list.key.split(':');
  if (FIXED.includes(kind)) {
    const name = tr(`list.${kind}`);
    return {name, description: tr(`list.${kind}Text`), label: kind === 'daily' ? tr('list.dailyLabel') : name};
  }
  const name = kind === 'genre' ? tr('list.genre', {genre: tr(`genre.${slug}`)}) : list.name;
  let description = list.description || '';
  const about = /^Artistas similares a (.+?): (.+)\.$/.exec(description);
  const by = /^Canciones de (.+)\.$/.exec(description);
  if (kind === 'genre') description = by ? tr('list.by', {names: names(by[1])}) : tr('list.genreText');
  else if (about) description = tr('list.similarText', {seed: about[1], names: names(about[2])});
  return {name, description, label: kind === 'genre' ? tr(`genre.${slug}`) : name.replace(/^Mix /, '')};
}

const PASSING = ['denied', 'limited', 'failed'];

/** Why Inicio has no lists, or fewer than it could: a text and whether asking again by hand helps. `null` when there
 * is nothing to say: while it updates, or with every list in place. */
export function whyMissing(status, lists) {
  if (status.updating) return null;
  if (status.error) return {text: 'home.updateFailed', again: true};
  if (PASSING.includes(status.reason)) return {text: `home.reason.${status.reason}`, again: true};
  if (lists) return null;
  if (status.reason === 'disabled') return {text: 'home.reason.disabled', again: false};
  const text = {insufficient_profile: 'home.listenFirst', no_similar_results: 'home.noSimilar'}[status.profile];
  return {text: text || 'home.noProfile', again: false};
}

/** What changed between the choices as they were read and as the person leaves them; `null` when nothing did. */
export function changes(before, now) {
  const out = {};
  const ids = list => list.map(a => a.channelId).join('\n');
  if (ids(before.artists) !== ids(now.artists)) out.artists = now.artists.map(({name, channelId}) => ({name, channelId}));
  if ([...before.genres].sort().join() !== [...now.genres].sort().join()) out.genres = now.genres;
  for (const key of ['profile', 'external']) if (before[key] !== now[key]) out[key] = now[key];
  return Object.keys(out).length ? out : null;
}


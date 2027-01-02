// What could be updated, for this person and this device. The server compares the versions (server/src/updates.rs):
// the app hears of a newer server, and whoever administers of a newer release.
const KEY = 'requiem:update-later';

/** The page of a published version. Never an address that somebody else says. */
export const releasePage = version => `https://github.com/davalonie/requiem/releases/tag/v${encodeURIComponent(version)}`;
export const RELEASES = 'https://github.com/davalonie/requiem/releases';

const put = storage => { try { return JSON.parse(storage.getItem(KEY)) || {}; } catch { return {}; } };

/** «Ahora no»: quiet until the next version. */
export function notNow(notice, storage = localStorage) {
  try { storage.setItem(KEY, JSON.stringify({...put(storage), [notice.kind]: notice.version})); } catch { /* It will say it again. */ }
}

/**
 * The one thing to say, or null.
 * @param {() => Promise<{version: string, problem?: {message: string, update: string}}>} [o.app] the installed app;
 *   a browser has none. `problem`: it and the server no longer understand each other, which cannot be put off.
 * @param {(path: string) => Promise<any>} o.ask the server
 */
export async function findUpdate({app, ask, storage = localStorage}) {
  const mine = await app?.().catch(() => null);
  let said = null;
  try { said = await ask('/api/updates' + (mine?.version ? `?app=${encodeURIComponent(mine.version)}` : '')); }
  catch { /* Without connection, or an older server that does not know. */ }
  if (mine?.problem) return {kind: 'problem', ...mine.problem, version: said?.app ?? null};
  const later = put(storage);
  if (said?.app && later.app !== said.app) return {kind: 'app', version: said.app, own: mine.version};
  const latest = said?.server?.latest;
  // First the app, which is a moment; a server that is behind waits for the next time.
  if (latest && !said.app && later.server !== latest) return {kind: 'server', version: latest, own: said.version};
  return null;
}

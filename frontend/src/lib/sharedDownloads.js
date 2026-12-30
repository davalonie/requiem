// A playlist that becomes a shared one has another id: what this device keeps of it goes on under the new one.
import {desktop, mobile} from './native.js';
import {entryTrack} from './homelab.js';

/** `list`: the shared list as the server answered. Whatever fails, the old copy stays. */
export async function moveDownload(oldId, list, on = {desktop, mobile}) {
  const key = `playlist:${oldId}`, songs = list.items.map(entryTrack).filter(s => !s._pending);
  if (!songs.length) return;
  try {
    if (on.mobile) {
      if (!(await on.mobile.downloads()).rows.some(r => r.key === key)) return;
      const kept = await on.mobile.pin({id: list.id, kind: 'mixed', title: list.name, tracks: songs});
      if (!kept?.restricted) await on.mobile.unpin({key});
    } else if (on.desktop) {
      let rows;on.desktop.kept.state.subscribe(now => rows = now.rows)();
      if (!rows.some(r => r.key === key)) return;
      await on.desktop.kept.keep({kind: 'mixed', id: list.id, title: list.name, cover: list.coverArt, songs});
      await on.desktop.kept.remove(key);
    }
  } catch { /* The songs are still here, under the old name. */ }
}

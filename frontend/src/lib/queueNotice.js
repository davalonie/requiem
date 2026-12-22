// On the phone, the notice of MainScreen for MusicPlayer.queued: only when the song went into the queue
// (with an empty queue it just plays and nothing is said), naming it, with an undo for that insertion
// alone; a newer one takes the place of the one showing (collectLatest).
import {showToast} from './stores/toastStore.js';
import {tr} from './i18n.js';
import {undoPlayNext,addToQueue,playNext} from './stores/playerStore.js';
import {mobile} from './native.js';

export const queuedMessage = (title, kind) => tr(kind === 'next' ? 'queued.next' : kind === 'end' ? 'queued.end' : 'queued.add', {title});

export function queuedNotice(entry, song, kind = 'add') {
  return Promise.resolve(entry).then(queued => {
    if (queued?.token) showToast(queuedMessage(song.title, kind), 'info', () => undoPlayNext(queued), {replace: 'queue'});
  });
}

// A song row slid to the right (swipeRow) joins the queue: on the phone after what was queued by hand, as in the
// app; on the web right after the song that plays, and its notice says so.
export function slideToQueue(song) {
  if (mobile) return queuedNotice(addToQueue(song), song);
  const token = playNext(song);
  showToast(tr('search.playsNext'), 'info', () => undoPlayNext(token));
}

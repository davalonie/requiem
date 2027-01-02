// The iPhone app (#55): the phone interface's orders, with the names of Android's (../android/device.js), over src-tauri/src/phone.
// What is under /api/ needs no order: the app answers it from the person's server, with the session it keeps. The player
// says words, and this page puts them in the person's language.
import { tr } from '../../lib/i18n.js';
import { manualInboxError, validateManualAudio } from '../../lib/manualInbox.js';
import { followJobs } from './jobs.js';

/** The contract of GET /api/version that this app speaks, as ApiCompat.kt. */
const CLIENT_API = 1, MIN_SERVER_API = 1;
const SONGS_PAGE = 500, HISTORY = 20, MAX_IMAGE = 8 * 1024 * 1024;
const LABELS = {album: 'offline.kindAlbum', playlist: 'offline.kindPlaylist', mixed: 'offline.kindMixed'};
const text = value => JSON.stringify(value ?? null);

/** A song as the player keeps it: without the marks of the list it was in. One from outside carries its picture along. */
export function plain(song) {
  const kept = Object.fromEntries(Object.entries(song).filter(([name]) => !name.startsWith('_')));
  const who = song._musicTrack ?? song.musicTrack;
  return who && who.source !== 'navidrome' ? {...kept, musicTrack: who, coverArt: song._previewThumb || song.coverArt || null} : kept;
}

/** Whether the app and its server understand each other; when not, the one to update. */
export function verdict(status, said) {
  if (status === 404) return 'server';
  if (status < 200 || status > 299 || !said) return undefined;
  if ((said.api ?? 0) < MIN_SERVER_API) return 'server';
  return (said.min_client_api ?? 0) > CLIENT_API ? 'app' : null;
}

export function createIphone({ask, listen, kept, fetch, storage, reload}) {
  const heard = {notice: new Set(), network: new Set(), changed: new Set(), update: new Set()};
  const tell = (name, detail) => heard[name].forEach(hear => hear(detail));
  let owner = '';
  const key = name => `requiem:${owner}:${name}`;
  const read = (name, otherwise) => { try { return JSON.parse(storage.getItem(key(name))) ?? otherwise; } catch { return otherwise; } };
  const write = (name, value) => storage.setItem(key(name), JSON.stringify(value));

  let shelf = {rows: [], songs: {}, bytes: 0, problem: null}, downloadsRevision = 0;
  kept.state.subscribe(now => { shelf = now; downloadsRevision += 1; tell('changed'); });
  void listen('changed', () => tell('changed'));
  void listen('network', ({payload}) => tell('network', payload));
  void listen('notice', ({payload}) => {
    const message = payload.skipped ? tr('offline.skipping', {count: payload.skipped}) : payload.nothingHere ? tr('offline.nothingNext') : null;
    if (message || payload.libraryChanged) tell('notice', {message, libraryChanged: payload.libraryChanged, long: true});
  });

  /** A song this phone has or is bringing, in the words of Android's menus. */
  const stateOf = (id, how) => !shelf.rows.some(r => r.key === 'song:' + id) ? 'IN_COLLECTION' : how === 'done' ? 'DOWNLOADED' : 'DOWNLOADING';

  async function request({path, method = 'GET', body, type = 'application/json', revision, albumGroups, kept: only}) {
    const headers = {...(owner ? {'X-Music-Owner': owner} : {}), ...(body ? {'Content-Type': type} : {}),
      ...(revision !== undefined ? {'X-Item-Revision': String(revision)} : {}), ...(albumGroups ? {'X-Requiem-Albums': '1'} : {}), ...(only ? {'X-Requiem-Kept': 'only'} : {})};
    const answer = await fetch(path, {method, body: body || undefined, headers});
    const said = {status: answer.status, text: await answer.text()};
    if (said.status === 401 && !only) { await ask('sign_out', {ended: true}); reload(); }
    if (answer.ok && method !== 'GET' || /^\/api\/library\/(un)?star\?/.test(path)) await follow(method, path, said);
    return said;
  }

  /** What the page changed on the server, for the player and the lists that are open. */
  async function follow(method, path, {text: said}) {
    const url = new URL(path, 'http://x'), order = url.pathname.split('/').at(-1);
    if (order === 'star' || order === 'unstar') {
      if (JSON.parse(said)?.['subsonic-response']?.status !== 'ok') return;
      await ask('player_command', {action: 'starred', data: {ids: url.searchParams.getAll('id'), starred: order === 'star' ? new Date().toISOString() : null}});
    } else if (!(method === 'DELETE' && url.pathname.startsWith('/api/track/')) && !(method === 'PUT' && url.pathname === '/api/track-preferences')) return;
    tell('notice', {message: null, libraryChanged: true});
  }

  /** `only`: what the app kept of it, which may be nothing. */
  async function get(path, only) {
    const {status, text: said} = await request({path, kept: only});
    if (only && status === 404) return null;
    if (status < 200 || status > 299) throw new Error(tr('error.service'));
    return JSON.parse(said);
  }
  async function library(path, only) {
    const answer = await get('/api/library/' + path, only), said = answer?.['subsonic-response'];
    if (only && !answer) return null;
    if (said?.status !== 'ok') throw new Error(tr('error.service'));
    return said;
  }

  const jobs = followJobs({
    async ask(id) {
      const {status, text: said} = await request({path: '/api/status/' + encodeURIComponent(id)});
      if (status === 404) return {status: 'error'}; // The server forgot it: nobody will end it.
      return status === 200 ? JSON.parse(said) : null;
    },
    load: () => read('jobs', {}), save: now => write('jobs', now),
    ended({title, status, error}) {
      const done = status === 'done';
      tell('notice', {message: done ? tr('download.arrived', {title}) : tr('download.broke', {title, error: error || tr('error.service')}), libraryChanged: done, long: !done});
    },
  });

  const keep = (kind, id, title, tracks, subtitle) => kept.keep({kind, id, title, subtitle, songs: tracks.map(plain)});
  const command = (action, data = {}) => ask('player_command', {action, data});

  const music = {
    async compat() {
      const version = await ask('version');
      let said;
      try { said = await fetch('/api/version', {headers: {}}); } catch { return {ok: false, offline: true, version}; }
      const update = verdict(said.status, await said.json().catch(() => null));
      if (update === undefined) return {ok: false, offline: true, version};
      return update ? {ok: false, version, update, message: tr(update === 'app' ? 'update.appBehind' : 'update.serverBehind')} : {ok: true, version};
    },
    async identity() {
      const who = await ask('who'), {shuffleMode} = await ask('phone_settings');
      owner = who.userId;
      jobs.start();
      return {...who, shuffleMode, searchSource: read('searchSource', 'youtube_music')};
    },
    request,
    async logout() {
      for (const name of ['history', 'jobs', 'searchSource']) storage.removeItem(key(name));
      await ask('sign_out', {ended: false});
      reload();
    },
    async command({action, ...data}) {
      if (action === 'beginPlay') return {epoch: 0}; // Here one thread hears everything in order.
      if (action === 'prepare') return void await request({path: `/api/preview/${encodeURIComponent(data.videoId)}/prepare`, method: 'POST'});
      if (action === 'similar') {
        const {status} = await request({path: '/api/home/settings', method: 'PUT', body: text({continue_similar: data.enabled})});
        if (status > 299) throw new Error(tr('player.updateFailed'));
        return command('continuation', data);
      }
      if (action === 'like') return command('like', {at: new Date().toISOString()});
      if (data.track) data.track = plain(data.track);
      if (data.tracks) data.tracks = data.tracks.map(plain);
      return command(action, data);
    },
    async snapshot({revision, downloadsRevision: seen, serverDownloadRevision}) {
      const now = await ask('player_snapshot', {revision: revision >= 0 ? revision : null});
      return {...now, error: now.error && tr(`phoneError.${now.error}`), listenProblem: now.listenProblem ? tr('phone.listensUnsaved') : null,
        offlineProblem: shelf.problem ? tr(`offline.problem.${shelf.problem}`) : null,
        downloadsRevision, serverDownloadRevision: jobs.revision(),
        ...(seen === downloadsRevision ? {} : {songDownloads: Object.fromEntries(Object.entries(shelf.songs).map(([id, how]) => [id, stateOf(id, how)]))}),
        ...(serverDownloadRevision === jobs.revision() ? {} : {serverDownloads: jobs.states()})};
    },
    async deviceSettings() {
      return {...await ask('phone_settings'), offlineCount: shelf.rows.length, offlineBytes: shelf.bytes};
    },
    async changeDeviceSetting({setting, value}) {
      if (setting === 'language') return {}; // The page keeps it, as in a browser.
      if (setting === 'searchSource') return void write('searchSource', value);
      if (setting === 'removeOffline') { for (const row of shelf.rows) await kept.remove(row.key); return; }
      await ask('phone_setting', {setting, value});
    },
    async searchHistory({action, query}) {
      let history = read('history', []);
      if (action === 'clear') history = [];
      else if (action) history = history.filter(q => q.toLowerCase() !== query.toLowerCase());
      if (action === 'record') history = [query, ...history].slice(0, HISTORY);
      if (action) write('history', history);
      return {history};
    },
    async downloads() {
      return {rows: shelf.rows.map(row => ({...row, running: !shelf.problem && row.done + row.failed < row.total})).reverse()};
    },
    offlineTracks: async ({key: of}) => ({songs: await kept.songs(of === 'all' ? null : of)}),
    async pin({id, kind = 'playlist', title, tracks}) {
      if (tracks.some(t => (t._musicTrack?.source ?? 'navidrome') !== 'navidrome')) return {restricted: true};
      await keep(kind, id, title, tracks, `${tr(LABELS[kind])} · ${tr('offline.songs', {count: tracks.length})}`);
      return {};
    },
    unpin: ({key: of}) => kept.remove(of),
    async songDownload({id, track, action}) {
      if (action === 'save') await keep('song', id, track.title, [track], track.artist || '');
      else if (action === 'remove') await kept.remove('song:' + id);
      await kept.refresh();
      return {state: id in shelf.songs ? stateOf(id, shelf.songs[id]) : 'NONE'};
    },
    async playlists({id, cached}) {
      if (id) return {playlist: (await library('getPlaylist?id=' + encodeURIComponent(id), cached))?.playlist};
      const said = await library('getPlaylists', cached);
      return {playlists: said ? said.playlists?.playlist ?? [] : undefined};
    },
    async librarySongs({cached} = {}) {
      const songs = [];
      for (let from = 0; ; from += SONGS_PAGE) {
        const said = await library(`search3?query=%20&songCount=${SONGS_PAGE}&songOffset=${from}&artistCount=0&albumCount=0`, cached);
        const more = said?.searchResult3?.song ?? [];
        songs.push(...more);
        if (more.length < SONGS_PAGE) return {songs};
      }
    },
    trackDownload: async ({videoId, title, jobId}) => jobs.follow(videoId, title, jobId),
    async addListener(name, hear) {
      heard[name].add(hear);
      return {remove: () => heard[name].delete(hear)};
    },
  };
  /** The files that the person gives, chosen by the page itself. With the names of Android's. */
  const files = {
    openBulkImport: () => ask('open_import'),
    async pickCover({kind, id}) {
      const file = await choose('image/jpeg,image/png,image/webp');
      if (!file) return {cancelled: true};
      if (file.size > MAX_IMAGE) throw new Error(tr('playlists.coverTooBig'));
      const path = kind === 'artist' ? `/api/artist-photos/${encodeURIComponent(id)}` : `/api/playlist-covers/${kind}/${encodeURIComponent(id)}`;
      return send({path, method: 'PUT', type: file.type}, file, () => tr('phone.imageFailed'));
    },
    async pickManualAudio({id, revision}) {
      const file = await choose('.mp3,audio/mpeg');
      if (!file) return {cancelled: true};
      validateManualAudio(file);
      return send({path: `/api/manual-inbox/${encodeURIComponent(id)}/upload`, method: 'POST', type: 'audio/mpeg', revision}, file, manualInboxError);
    },
  };
  async function send(how, file, why) {
    const {status} = await request({...how, body: await file.arrayBuffer()});
    if (status > 299) throw new Error(why({status}));
    return {};
  }
  return {music, files};
}

/** One file, or null when the person changes their mind. */
const choose = accept => new Promise(resolve => {
  const input = Object.assign(document.createElement('input'), {type: 'file', accept});
  input.addEventListener('change', () => resolve(input.files[0] ?? null));
  input.addEventListener('cancel', () => resolve(null));
  input.click();
});

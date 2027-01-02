import assert from 'node:assert/strict';
import test from 'node:test';
import { createIphone, plain, verdict } from '../src/platform/ios/device.js';
import { followJobs } from '../src/platform/ios/jobs.js';


/** The app and the server behind the page. `answers`: what each path gives, a [status, body] or a function. */
function phone({answers = {}, orders = {}, shelf = {}} = {}) {
  const asked = [], sent = [], store = new Map(), hears = {};
  let see;
  const state = {rows: [], songs: {}, bytes: 0, problem: null, ...shelf};
  const made = createIphone({
    ask: async (order, data) => {
      asked.push([order, data]);
      const said = {who: {userId: 'u1', username: 'ana'}, phone_settings: {shuffleMode: 'classic'}, version: '1.0.0', ...orders}[order];
      return typeof said === 'function' ? said(data) : said;
    },
    listen: async (name, hear) => { hears[name] = payload => hear({payload}); },
    kept: {state: {subscribe(run) { see = run; run(state); }}, keep: async chosen => asked.push(['keep', chosen]), remove: async key => asked.push(['remove', key]),
      refresh: async () => {}, songs: async () => []},
    fetch: async (path, how) => {
      sent.push([path, how]);
      const [status, body] = answers[path.split('?')[0]] ?? [200, {}];
      return new Response(typeof body === 'string' ? body : JSON.stringify(body), {status});
    },
    storage: {getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, v), removeItem: k => store.delete(k)},
    reload: () => asked.push(['reload']),
  });
  return {...made, asked, sent, store, hears, see: now => see({...state, ...now})};
}

test('a song travels without the marks of its list, and one from outside with its picture', () => {
  assert.deepEqual(plain({id: '1', title: 'A', _from: 'B', _playlist: {}}), {id: '1', title: 'A'});
  const outside = {id: 'youtube|x', title: 'A', _previewThumb: 'https://i/x.jpg', _musicTrack: {source: 'youtube', source_id: 'x'}};
  assert.deepEqual(plain(outside), {id: 'youtube|x', title: 'A', musicTrack: outside._musicTrack, coverArt: 'https://i/x.jpg'});
});

test('the older of the app and its server is the one to update', () => {
  assert.equal(verdict(200, {api: 1, min_client_api: 1}), null);
  assert.equal(verdict(200, {api: 9, min_client_api: 9}), 'app');
  assert.equal(verdict(200, {}), 'server');
  assert.equal(verdict(404), 'server');
  assert.equal(verdict(503, {api: 1}), undefined, 'a server that fails says nothing of its version');
});

test('what is asked says whose it is, and the revision of what it changes', async () => {
  const {music, sent} = phone();
  await music.identity();
  await music.request({path: '/api/manual-inbox/7', method: 'PUT', body: '{}', revision: 4});
  assert.deepEqual(sent.at(-1)[1].headers, {'X-Music-Owner': 'u1', 'Content-Type': 'application/json', 'X-Item-Revision': '4'});
});

test('when the server ends the session, the app leaves it', async () => {
  const {music, asked} = phone({answers: {'/api/me': [401, {}]}});
  await music.request({path: '/api/me'});
  assert.deepEqual(asked, [['sign_out', {ended: true}], ['reload']]);
});

test('what the app did not keep is nothing, and not a failure', async () => {
  const {music, sent, asked} = phone({answers: {'/api/library/getPlaylists': [404, '']}});
  assert.deepEqual(await music.playlists({cached: true}), {playlists: undefined});
  assert.equal(sent[0][1].headers['X-Requiem-Kept'], 'only');
  await assert.rejects(music.playlists({}), /./);
  assert.deepEqual(asked, []);
});

test('a heart put in a list reaches the player', async () => {
  const {music, asked} = phone({answers: {'/api/library/unstar': [200, {'subsonic-response': {status: 'ok'}}]}});
  await music.request({path: '/api/library/unstar?id=a&id=b'});
  assert.deepEqual(asked, [['player_command', {action: 'starred', data: {ids: ['a', 'b'], starred: null}}]]);
});

test('the words of the player are said in the language of the person, and the downloads only when they change', async () => {
  const {music, see} = phone({orders: {player_snapshot: {revision: 1, error: 'reconnecting'}}, shelf: {rows: [{key: 'song:1', done: 0, failed: 0, total: 1}], songs: {1: 'waiting', 2: 'done'}}});
  const first = await music.snapshot({revision: -1, downloadsRevision: -1, serverDownloadRevision: -1});
  assert.match(first.error, /Reintentando/);
  assert.deepEqual(first.songDownloads, {1: 'DOWNLOADING', 2: 'IN_COLLECTION'});
  const again = await music.snapshot({revision: 1, downloadsRevision: first.downloadsRevision, serverDownloadRevision: first.serverDownloadRevision});
  assert.ok(!('songDownloads' in again) && !('serverDownloads' in again));
  see({problem: 'wifi'});
  assert.match((await music.snapshot({revision: 1, downloadsRevision: first.downloadsRevision})).offlineProblem, /Wi‑Fi/);
});

test('songs that are not in the library are not kept on the phone', async () => {
  const {music, asked} = phone();
  assert.deepEqual(await music.pin({id: 'p', title: 'P', tracks: [{id: 'youtube|x', _musicTrack: {source: 'youtube'}}]}), {restricted: true});
  assert.deepEqual(asked, []);
});

test('the searches of each person are theirs, and go away with them', async () => {
  const {music, store, asked} = phone();
  await music.identity();
  await music.searchHistory({action: 'record', query: 'Faro'});
  await music.searchHistory({action: 'record', query: 'mar'});
  assert.deepEqual(await music.searchHistory({action: 'record', query: 'faro'}), {history: ['faro', 'mar']});
  assert.ok([...store.keys()].every(name => name.startsWith('requiem:u1:')));
  await music.logout();
  assert.equal(store.size, 0);
  assert.deepEqual(asked.slice(-2), [['sign_out', {ended: false}], ['reload']]);
});

test('a download of the server is told once, and goes on after opening the app again', async t => {
  t.mock.timers.enable({apis: ['setInterval']});
  const told = [];
  let kept = {}, said = {status: 'downloading'};
  const make = () => followJobs({ask: async () => said, load: () => kept, save: now => { kept = now; }, ended: job => told.push([job.title, job.status, job.error]), every: 1e6});
  const before = make();
  before.start();
  before.follow('v1', 'Lisboa', 'j1');
  await before.look();
  assert.deepEqual(before.states(), {v1: 'downloading'});
  const after = make();
  after.start();
  said = null;
  await after.look();
  assert.deepEqual(after.states(), {v1: 'downloading'}, 'without an answer nothing is known');
  said = {status: 'done'};
  await after.look();
  await after.look();
  assert.deepEqual(told, [['Lisboa', 'done', undefined]]);
  assert.deepEqual(kept, {});
});

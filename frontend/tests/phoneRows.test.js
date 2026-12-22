// The rows of a song on the phone, drawn from the real components: favourites are in the song menu and not in the row (#50).
import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

globalThis.localStorage ??= {getItem: () => null, setItem() {}, removeItem() {}, clear() {}, key: () => null, length: 0};
// What the rows ask a browser for while they are drawn.
globalThis.requestAnimationFrame ??= () => 0;
globalThis.cancelAnimationFrame ??= () => {};
globalThis.RequiemPage = {state: () => '{"signedIn":true,"forget":false}'};

const songs = [{id: 'a', title: 'Marea', artist: 'Mar', duration: 200, starred: '2026-01-01'}, {id: 'b', title: 'Faro', artist: 'Mar', duration: 180}];

test('no heart in the rows of the phone, in either language', async t => {
  const vite = await createServer({mode: 'android', appType: 'custom', logLevel: 'error', optimizeDeps: {noDiscovery: true}, server: {middlewareMode: true, hmr: false, ws: false, watch: null}});
  t.after(() => vite.close());
  const load = path => vite.ssrLoadModule(path);
  const { render } = await load('svelte/server');
  const { default: List } = await load('/src/components/TrackList.svelte');
  const { default: Playlist } = await load('/src/components/PhonePlaylist.svelte');
  const { choose } = await load('/src/lib/i18n.js');
  const draw = (component, props) => render(component, {props}).body;
  assert.match(draw(List, {songs}), /ph-heart/, 'the test can see a heart when there is one');
  for (const language of ['es', 'en']) {
    choose(language);
    const html = draw(Playlist, {title: 'Costa', songs, playlistId: 'p1'});
    assert.match(html, /Faro/);
    assert.equal((html.match(/phone-dots/g) ?? []).length, songs.length, 'the song menu is still in each row');
    assert.doesNotMatch(html, /ph-heart/);
  }
});

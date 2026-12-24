// The song rows of Buscar and of the pages opened from it: one row for the library and for YouTube Music (#48).
import test from 'node:test';
import assert from 'node:assert/strict';
import { modules } from './drawing.js';

const result = {videoId: 'abc123', title: 'Marea', channel: 'Mar', duration: 200, thumbnail: 'https://example.org/marea.jpg'};

test('a song of YouTube Music becomes a row like any other, with what its page knows', async t => {
  const load = await modules(t, 'production');
  const { externalSong, isExternal, sameSong } = await load('/src/lib/externalSongs.js');
  const song = externalSong(result);
  assert.deepEqual([song.title, song.artist, song._musicTrack.source, song._musicTrack.source_id], ['Marea', 'Mar', 'youtube', 'abc123']);
  assert.equal(song._previewThumb, result.thumbnail);
  const inAlbum = externalSong({videoId: 'abc123', title: 'Marea', trackNumber: 4}, {artist: 'Mar', album: 'Costa', thumbnail: 'https://example.org/costa.jpg'});
  assert.deepEqual([inAlbum.artist, inAlbum.album, inAlbum.track, inAlbum._previewThumb], ['Mar', 'Costa', 4, 'https://example.org/costa.jpg']);
  assert.ok(isExternal(song) && !isExternal({id: 'a', title: 'Faro'}));
  assert.ok(sameSong(song, {...inAlbum, id: 'other'}), 'the same video is the same song');
  assert.ok(!sameSong(song, null) && !sameSong({id: 'a'}, {id: 'b'}), 'two songs of the library are told apart by id');
});

test('the rows of an external song: menu always, favourite only for the library, download state in words', async t => {
  for (const mode of ['android', 'production']) {
    const load = await modules(t, mode);
    const { render } = await load('svelte/server');
    const { default: List } = await load('/src/components/TrackList.svelte');
    const { externalSong } = await load('/src/lib/externalSongs.js');
    const { serverDownloads } = await load('/src/lib/stores/playerStore.js');
    const { choose } = await load('/src/lib/i18n.js');
    const rows = () => render(List, {props: {songs: [externalSong(result), {id: 'a', title: 'Faro', artist: 'Mar', duration: 180}], tools: false}}).body;
    choose('en');
    serverDownloads.set({});
    assert.equal((rows().match(/Options for /g) ?? []).length, 2);
    assert.equal((rows().match(/ph ph-heart/g) ?? []).length, 1, 'the heart stays on the song of the library');
    assert.doesNotMatch(rows(), /Downloading/);
    serverDownloads.set({abc123: 'running'});
    assert.match(rows(), /Downloading · Mar/);
    choose('es');
    assert.match(rows(), /Descargando · Mar/);
  }
});

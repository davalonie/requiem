<script>
  import {t, tr} from '../lib/i18n.js';
  import {onMount} from 'svelte';
  import {releaseType} from '../lib/releases.js';
  import {getAlbum, download as downloadApi} from '../lib/api.js';
  import {externalSong} from '../lib/externalSongs.js';
  import {mobile} from '../lib/native.js';
  import {downloadRow, trackJob} from '../lib/jobs.js';
  import {serverDownloads} from '../lib/stores/playerStore.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import PhoneAlbumPage from './PhoneAlbumPage.svelte';
  import PlaylistDetail from './PlaylistDetail.svelte';

  // An album of YouTube Music, on the same pages as one of the library. Its download button saves its songs
  // in the library.
  export let browseId = '';
  export let title = '';

  let album = null, loading = true, error = '', saving = false;
  let owned = new Set();   // songs the library already had

  async function load() {
    loading = true; error = '';
    try { album = await getAlbum(browseId); }
    catch (e) { error = e.message; }
    finally { loading = false; }
  }
  onMount(() => { void load(); });
  $: name = album?.title || title;
  $: songs = (album?.tracks || []).map((track, i) => ({_from: name,
    ...externalSong({...track, trackNumber: track.trackNumber || i + 1}, {artist: album.artist, album: album.title, thumbnail: album.thumbnail})}));
  $: missing = (album?.tracks || []).filter(track => !downloadRow($serverDownloads[track.videoId], owned.has(track.videoId)).disabled);
  $: saved = !!album && !missing.length;

  async function save() {
    if (!missing.length || saving) return;
    saving = true;
    showToast(tr('album.downloading', {title: album.title, songs: tr('common.songs', {count: missing.length})}), 'info');
    try {
      for (const track of missing) {
        const artist = track.artist || album.artist;
        try {
          const {jobId} = await downloadApi(track.videoId, artist, track.title, 'youtube_music', album.title);
          trackJob(jobId, artist, track.title);
        } catch (e) {
          if (e.status === 409 && e.detail === 'already in library') { owned = new Set([...owned, track.videoId]); continue; }
          showToast(tr('album.failed', {title: track.title, error: e.message}), 'error');
        }
      }
    } finally { saving = false; }
  }
  $: action = $t(saving ? 'album.queuing' : saved ? 'download.done' : 'album.downloadAll');
  $: icon = saving ? 'ph ph-circle-notch animate-spin-slow' : saved ? 'ph ph-check-circle' : 'ph ph-download-simple';
</script>

{#if mobile}
  <PhoneAlbumPage title={name} artist={album?.artist} cover={album?.thumbnail || ''} {songs} {loading} {error} {load} on:back>
    <button class="pin save" aria-label={action} title={action} disabled={saving || saved} on:click={save}><i aria-hidden="true" class={icon}></i></button>
  </PhoneAlbumPage>
{:else}
  <PlaylistDetail title={name} eyebrow={album?.type ? releaseType(album.type) : $t('collection.album')} description={album?.artist || ''}
    meta={album ? [album.year, $t('common.songs', {count: songs.length})].filter(Boolean).join(' · ') : ''}
    covers={album?.thumbnail ? [album.thumbnail] : []} thumbs={false} rows={songs.map(queue => ({queue, art: ''}))} {loading} notice={error} on:back>
    <button slot="actions" class="save" aria-label={action} title={action} disabled={!album || saving || saved} on:click={save}><i aria-hidden="true" class={icon}></i></button>
  </PlaylistDetail>
{/if}

<style>
  .save{width:44px;height:44px;flex:none;border-radius:50%;display:grid;place-items:center;font-size:1.55rem;color:#ffffffb0}
  .save:hover:not(:disabled){color:#fff;background:#ffffff12}
  .save:disabled{color:var(--color-requiem-accent);cursor:default}
</style>

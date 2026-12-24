<script>
  import {t} from '../lib/i18n.js';
  import {createEventDispatcher, onMount} from 'svelte';
  import {getArtist, getArtistSongs} from '../lib/api.js';
  import {externalSong} from '../lib/externalSongs.js';
  import ArtistView from './ArtistView.svelte';
  import AlbumGrid from './AlbumGrid.svelte';
  import TrackList from './TrackList.svelte';

  // An artist of YouTube Music, on the same page as one of the library: main songs (or all), albums and singles.
  export let channelId = '';
  export let name = '';
  const dispatch = createEventDispatcher();
  let artist = null, loading = true, error = '';
  let all = null, loadingAll = false, moreError = '';

  async function load() {
    loading = true; error = ''; all = null;
    try { artist = await getArtist(channelId); }
    catch (e) { error = e.message; }
    finally { loading = false; }
  }
  onMount(() => { void load(); });
  async function showAll() {
    if (loadingAll) return;
    loadingAll = true; moreError = '';
    try { all = await getArtistSongs(channelId); }
    catch (e) { moreError = e.message; }
    finally { loadingAll = false; }
  }
  $: shown = artist?.name || name;
  $: songs = (all || artist?.topSongs || []).map(song => ({_from: shown, ...externalSong(song, {artist: shown})}));
  const cards = list => (list || []).map(a => ({key: a.browseId, name: a.title, cover: a.thumbnail, note: a.year || '', album: {browseId: a.browseId, title: a.title}}));
</script>

<ArtistView name={shown} picture={artist?.thumbnail || ''} about={artist?.description || ''} {loading} {error} {load} on:back>
  {#if songs.length}
    <h2>{$t(all ? 'artist.songs' : 'artist.topSongs')}</h2>
    <TrackList {songs} tools={false} heart={false} />
    {#if !all}<button class="more" disabled={loadingAll} on:click={showAll}><i aria-hidden="true" class="ph {loadingAll ? 'ph-circle-notch animate-spin-slow' : 'ph-caret-down'}"></i> {$t(loadingAll ? 'songs.loading' : 'artist.allSongs')}</button>{/if}
    {#if moreError}<p class="hint" role="alert">{moreError}</p>{/if}
  {/if}
  <AlbumGrid title={$t('search.albums')} albums={cards(artist?.albums)} on:open={e => dispatch('album', e.detail)} />
  <AlbumGrid title={$t('artist.singles')} albums={cards(artist?.singles)} on:open={e => dispatch('album', e.detail)} />
</ArtistView>

<style>
  .more{display:flex;align-items:center;gap:6px;min-height:44px;font-size:.9rem;font-weight:500;color:var(--color-requiem-muted)}
  .more:hover{color:#fff}
  .more:disabled{opacity:.5}
</style>

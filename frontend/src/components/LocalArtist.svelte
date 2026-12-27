<script>
  import {t,tr} from '../lib/i18n.js';
  // The page of an artist of the library, the same from Biblioteca, Buscar and Estadisticas: portrait and name,
  // then the songs the library credits to them and their albums.
  import {createEventDispatcher, onDestroy, onMount} from 'svelte';
  import {library, coverArtUrl, artSize} from '../lib/api.js';
  import {mobile} from '../lib/native.js';
  import {artistSummary} from '../lib/artistPage.js';
  import {awaitPhoto} from '../lib/artistPhoto.js';
  import TrackList from './TrackList.svelte';
  import ArtistView from './ArtistView.svelte';
  import AlbumGrid from './AlbumGrid.svelte';
  import ArtistPhoto from './ArtistPhoto.svelte';

  export let id;
  export let name = '';
  // The same artist found in YouTube Music (Buscar): a way to its catalogue from this page.
  export let external = null;
  const dispatch = createEventDispatcher();
  let artist = null, songs = [], albums = [], loading = true, error = '';
  let stopWaiting = () => {};
  // Of the library index, so a photo can be chosen; and whether its window is open.
  let own = false, choosing = false;

  async function load() {
    error = '';
    try {
      const r = await library('requiemArtist', {id});
      own = true;
      artist = r.artist || {}; songs = artist.song || []; albums = artist.album || [];
      stopWaiting();
      stopWaiting = awaitPhoto(artist.photoKey, photo => artist = {...artist, coverArt: photo.coverArt, photoCredit: photo.credit});
    } catch (e) {
      // An artist Navidrome lists but the library index folds into its performers (a joint credit): its albums.
      if (e.status !== 404) { error = e.message; return; }
      try { artist = (await library('getArtist', {id})).artist || {}; songs = []; albums = artist.album || []; }
      catch (e2) { error = e2.message; }
    } finally { loading = false; }
  }
  onMount(load);
  onDestroy(() => stopWaiting());
  $: shown = artist?.name || name;
</script>

<ArtistView name={shown} picture={artist?.coverArt ? coverArtUrl(artist.coverArt, artSize(96, 128, 300)) : ''}
  credit={artist?.photoCredit} meta={artist ? artistSummary(songs.length, albums.length) : ''} {loading} {error} {load} on:back>
  <svelte:fragment slot="head">
    {#if own}<button class="catalogue" on:click={() => choosing = true}>{$t('artistphoto.change')}</button>{/if}
    {#if external}<button class="catalogue" on:click={() => dispatch('external', external)}>{$t('artist.youtube')}</button>{/if}
  </svelte:fragment>
  {#if !songs.length && !albums.length}<p class="hint">{$t('artist.none')}</p>{/if}
  {#if songs.length}
    <h2>{$t('search.songs')}</h2>
    <TrackList {songs} keep={{kind:'artist',id,title:shown,cover:artist?.coverArt}} tools={!mobile} heart={!mobile} onRefresh={load} />
  {/if}
  <AlbumGrid title={$t('search.albums')} on:open={e => dispatch('album', e.detail)}
    albums={albums.map(a => ({key: a.id, name: a.name, note: a.year || $t('collection.album'), cover: a.coverArt ? coverArtUrl(a.coverArt, artSize(160, 200, 300)) : '', album: a}))} />
</ArtistView>

{#if choosing}<ArtistPhoto {id} name={shown} chosen={!!artist?.photoChosen} on:changed={load} on:close={() => choosing = false} />{/if}

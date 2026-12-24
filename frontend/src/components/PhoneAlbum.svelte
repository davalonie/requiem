<script>
  import {onMount} from 'svelte';
  import {library, coverArtUrl} from '../lib/api.js';
  import PhoneAlbumPage from './PhoneAlbumPage.svelte';
  import PhoneDownloads from './PhoneDownloads.svelte';

  // An album of the library on the phone.
  export let id, title;
  let album = null, error = '';
  async function load() {
    try { album = (await library('getAlbum', {id})).album; error = ''; }
    catch (e) { error = e.message; }
  }
  onMount(() => { void load(); });
  $: songs = album?.song || [];
</script>

<PhoneAlbumPage title={album?.name || title} artist={album?.artist} cover={songs[0]?.coverArt ? coverArtUrl(songs[0].coverArt, 500) : ''}
  {songs} duration={album?.duration} loading={!album} {error} {load} on:back>
  <PhoneDownloads {id} title={album?.name || title} tracks={songs} kind="album" />
</PhoneAlbumPage>

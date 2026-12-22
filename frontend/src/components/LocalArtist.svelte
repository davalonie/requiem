<script>
  import {t,tr} from '../lib/i18n.js';
  // The page of an artist of the library, the same from Biblioteca, Buscar and Estadisticas: portrait and name,
  // then the songs the library credits to them and their albums.
  import {createEventDispatcher, onMount} from 'svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import {library, coverArtUrl, artSize} from '../lib/api.js';
  import {mobile} from '../lib/native.js';
  import {artistInitial, artistColor, artistSummary} from '../lib/artistPage.js';
  import TrackList from './TrackList.svelte';

  export let id;
  export let name = '';
  // The same artist found in YouTube Music (Buscar): a way to its catalogue from this page.
  export let external = null;
  const dispatch = createEventDispatcher();
  let artist = null, songs = [], albums = [], loading = true, error = '', noPicture = false;

  async function load() {
    error = '';
    try {
      const r = await library('requiemArtist', {id});
      artist = r.artist || {}; songs = artist.song || []; albums = artist.album || [];
    } catch (e) {
      // An artist Navidrome lists but the library index folds into its performers (a joint credit): its albums.
      if (e.status !== 404) { error = e.message; return; }
      try { artist = (await library('getArtist', {id})).artist || {}; songs = []; albums = artist.album || []; }
      catch (e2) { error = e2.message; }
    } finally { loading = false; noPicture = false; }
  }
  onMount(load);
  $: shown = artist?.name || name;
</script>

<section use:pullRefresh={load} class="local-artist" class:phone-artist={mobile}>
  <header class="head">
    <button class="back" data-phone-back data-back aria-label={$t('common.return')} on:click={() => dispatch('back')}><i aria-hidden="true" class="ph ph-arrow-left"></i></button>
    <div class="who">
      {#if artist?.coverArt && !noPicture}
        <img class="portrait" src={coverArtUrl(artist.coverArt, artSize(96, 128, 300))} alt="" on:error={() => noPicture = true}>
      {:else}
        <span class="portrait initial" style:background={artistColor(shown)} aria-hidden="true">{artistInitial(shown)}</span>
      {/if}
      <div class="names">
        <p class="eyebrow">{$t('search.artist')}</p>
        <h1>{shown}</h1>
        {#if artist}<p class="meta">{artistSummary(songs.length, albums.length)}</p>{/if}
        {#if external}<button class="catalogue" on:click={() => dispatch('external', external)}>{$t('artist.youtube')}</button>{/if}
      </div>
    </div>
  </header>

  {#if loading}<p class="hint" role="status">{$t('songs.loading')}</p>
  {:else if error}<p class="hint" role="alert">{error} <button class="link" on:click={load}>{$t('common.retry')}</button></p>
  {:else if !songs.length && !albums.length}<p class="hint">{$t('artist.none')}</p>
  {:else}
    {#if songs.length}
      <h2>{$t('search.songs')}</h2>
      <TrackList {songs} tools={!mobile} heart={!mobile} onRefresh={load} />
    {/if}
    {#if albums.length}
      <h2>{$t('search.albums')}</h2>
      <ul class="albums">
        {#each albums as a (a.id)}
          <li><button class="album" aria-label={$t('home.open',{name:a.name})} on:click={() => dispatch('album', a)}>
            <span class="cover">{#if a.coverArt}<img src={coverArtUrl(a.coverArt, artSize(160, 200, 300))} alt="" loading="lazy" on:error={e => e.currentTarget.hidden = true}>{/if}</span>
            <b>{a.name}</b><small>{a.year ? a.year : $t('collection.album')}</small>
          </button></li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>

<style>
  .local-artist{width:100%;max-width:64rem;margin:0 auto;padding-bottom:24px;overflow-x:hidden}
  .head{padding-top:8px}
  .back{width:48px;height:48px;margin-left:-12px;border-radius:50%;display:grid;place-items:center;font-size:1.4rem}
  .back:hover{background:#ffffff12}
  .who{display:flex;align-items:center;gap:16px;margin:4px 0 20px;min-width:0}
  .portrait{flex:none;width:96px;height:96px;border-radius:50%;object-fit:cover;background:#2e2e2e}
  .initial{display:grid;place-items:center;font-size:2.4rem;font-weight:700;color:#fff}
  .names{min-width:0}
  .eyebrow{font-size:.75rem;font-weight:600;letter-spacing:.06em;text-transform:uppercase;color:#ffffffa0}
  h1{font-size:clamp(1.5rem,6vw,2.6rem);font-weight:800;line-height:1.15;overflow-wrap:anywhere}
  .meta{color:#ffffff99;font-size:.85rem;margin-top:.25rem}
  .catalogue{margin-top:8px;padding:6px 14px;border-radius:16px;border:1px solid #ffffff33;font-size:.85rem;font-weight:500}
  h2{font-size:1.1rem;font-weight:700;margin:20px 0 8px}
  .hint{color:#b3b3b3;padding:24px 0;text-align:center}
  .albums{list-style:none;margin:0;padding:0;display:grid;grid-template-columns:repeat(auto-fill,minmax(140px,1fr));gap:16px}
  .album{width:100%;display:flex;flex-direction:column;gap:4px;text-align:left;min-width:0}
  .cover{display:block;width:100%;aspect-ratio:1;border-radius:8px;overflow:hidden;background:#2e2e2e}
  .cover img{width:100%;height:100%;object-fit:cover}
  .album b{font-weight:500;font-size:.95rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .album small{color:#b3b3b3;font-size:.8rem}
  @media(min-width:768px){.portrait{width:160px;height:160px}.initial{font-size:3.6rem}.who{gap:24px}}
</style>

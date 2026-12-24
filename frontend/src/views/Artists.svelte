<script>
  import {t,tr} from '../lib/i18n.js';
  import MaterialIcon from '../components/MaterialIcon.svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import {libraryArtist,showView} from '../lib/stores/viewStore.js';
  import LocalArtist from '../components/LocalArtist.svelte';
  import PlaylistDetail from '../components/PlaylistDetail.svelte';
  import {artistColor,artistCount,artistInitial} from '../lib/artistPage.js';
  import {artistGroups,artistOrders,shownArtists} from '../lib/artistList.js';
  import {followPhotos} from '../lib/artistPhoto.js';
  import {localRow,albumEntry} from '../lib/lists.js';
  import {mobile} from '../lib/native.js';
  import {createEventDispatcher,onDestroy} from 'svelte';
  import PhoneAlbum from '../components/PhoneAlbum.svelte';
  const dispatch=createEventDispatcher();
  import FastScroll from '../components/FastScroll.svelte';
  import {scrollInitial} from '../lib/fastScroll.js';
  import { library as libApi, coverArtUrl, artSize } from '../lib/api.js';

  // Navigation stack: [{ type, id?, label }]
  let stack = [{ type: 'artists', label: tr('search.artists') }];
  let loading = true;
  let error = '';

  // View data
  let artists = [];
  let artistFilter = '';
  let artistSort = 'name';
  let artistGroup = 'main';
  let stopPhotos = () => {};
  onDestroy(() => stopPhotos());
  let artistList;
  $: artistLabels = filteredArtists.map(a => order === 'albums' ? `${a.albumCount || 0} alb.` : order === 'songs' ? String(a.songCount || 0) : scrollInitial(a.name));
  // Artists whose picture could not be loaded show their initial instead of a broken image.
  let noPicture = new Set();
  let songs = [];

  $: if ($libraryArtist) {
    stack = [{type:'artists', label:tr('search.artists')}, {type:'artist',id:$libraryArtist.id,label:$libraryArtist.name,returnTo:$libraryArtist.returnTo}];
    libraryArtist.set(null);
  }
  $: top = stack[stack.length - 1];
  $: dispatch('detail',stack.length>1);
  $: groups = artistGroups(artists);
  $: filteredArtists = shownArtists(artists, {group: artistGroup, text: artistFilter, order: artistSort});
  $: orders = artistOrders(filteredArtists);
  $: order = orders.includes(artistSort) ? artistSort : 'name';

  $: top, loadCurrent();

  async function loadCurrent() {
    loading = true; error = '';
    try {
      if (top.type === 'artists') await loadArtists();
      else if (top.type === 'album' && !mobile) await loadAlbum(top.id);
    } catch (e) { error = e.message; }
    finally { loading = false; }
  }

  async function loadArtists() {
    const r = await libApi('requiemArtists');
    artists = (r.artists?.index || []).flatMap(i => i.artist || []);
    artistFilter = '';
    noPicture = new Set();
    stopPhotos();
    stopPhotos = followPhotos(r.artists?.photosSince, found => {
      artists = artists.map(a => found[a.id] ? {...a, coverArt: found[a.id]} : a);
      noPicture = new Set([...noPicture].filter(id => !found[id]));
    });
  }

  // The album opened from an artist's page, on the web: its cover once in the header, like Biblioteca → Albumes.
  let album = null;
  async function loadAlbum(id) {
    const r = await libApi('getAlbum', { id });
    album = r.album || null;
    songs = album?.song || [];
  }
  // Opened from Estadisticas or the player: going back returns there.
  function backFromArtist() {
    const from = top.returnTo;
    goTo(stack.length - 2);
    if (from && from !== 'library') showView(from);
  }

  function push(item) { stack = [...stack, item]; }
  function goTo(idx) { stack = stack.slice(0, idx + 1); }
</script>

<div use:pullRefresh={loadCurrent} class="artist-browser w-full max-w-5xl mx-auto p-4 md:p-8">
  {#if !mobile && top.type==='artists'}<h2 class="text-3xl font-bold mb-6">{$t('search.artists')}</h2>{/if}

  <!-- Breadcrumb -->
  {#if !mobile && top.type==='album'}
    <div class="flex items-center gap-2 text-sm text-requiem-muted mb-6 flex-wrap">
      {#each stack as crumb, i}
        {#if i < stack.length - 1}
          <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
          <span class="cursor-pointer hover:text-requiem-text transition-colors" on:click={() => goTo(i)} role="link" tabindex="0">{crumb.label}</span>
          <i class="ph ph-caret-right text-xs"></i>
        {:else}
          <span class="text-requiem-text font-medium">{crumb.label}</span>
        {/if}
      {/each}
    </div>
  {/if}

  {#if top.type === 'artist'}
    {#key top.id}<LocalArtist id={top.id} name={top.label} on:back={backFromArtist} on:album={e => push({ type: 'album', id: e.detail.id, label: e.detail.name })} />{/key}
  {:else if loading}
    <div class="flex items-center justify-center py-20 opacity-50">
      <i class="ph ph-circle-notch text-4xl animate-spin-slow"></i>
    </div>
  {:else if error}
    <div class="flex flex-col items-center justify-center py-20 text-red-400">
      <i class="ph ph-warning-circle text-5xl mb-4"></i><p>{error}</p>
    </div>
  {:else if top.type === 'artists'}
    {#if !artists.length}
      <div class="flex flex-col items-center justify-center py-20 opacity-50">
        <i class="ph ph-user-circle text-6xl mb-4"></i>
        <p class="text-lg">{$t('artists.none')}</p>
      </div>
    {:else}
      <div class="relative mb-4">
        <span aria-hidden="true" class="absolute left-4 top-1/2 -translate-y-1/2 text-requiem-muted"><MaterialIcon name="search" size={20} /></span>
        <input type="search" bind:value={artistFilter} placeholder={$t('artists.filter')} aria-label={$t('artists.filter')}
          class="w-full bg-requiem-surface text-requiem-text placeholder-requiem-muted rounded-xl py-2.5 pl-11 pr-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 border border-white/10 text-sm">
      </div>
      {#if groups.main && groups.guests && !artistFilter.trim()}
        <div class="artist-filters flex items-center gap-2 mb-2 text-sm flex-wrap" role="group" aria-label={$t('artists.groups')}>
          {#each [['main', $t('artists.main', {count: groups.main})], ['guests', $t('artists.guests', {count: groups.guests})]] as [id, label]}
            <button type="button" aria-pressed={artistGroup === id} on:click={() => artistGroup = id}
              class="px-3 py-1.5 rounded-lg border border-white/10 {artistGroup === id ? 'bg-white/10 text-requiem-text' : 'text-requiem-muted'}">{label}</button>
          {/each}
        </div>
      {/if}
      <div class="artist-filters flex items-center gap-2 mb-3 text-sm flex-wrap">
        <span class="text-requiem-muted mr-auto max-sm:order-1 max-sm:w-full" role="status">{$t('artists.count', {count: filteredArtists.length})}</span>
        {#each [['name', $t('playlists.byName')], ['songs', $t('artists.mostSongs')], ['albums', $t('artists.mostAlbums')]].filter(([id]) => orders.includes(id)) as [id, label]}
          <button type="button" aria-pressed={order === id} on:click={() => artistSort = id}
            class="px-3 py-1.5 rounded-lg border border-white/10 {order === id ? 'bg-white/10 text-requiem-text' : 'text-requiem-muted'}">{label}</button>
        {/each}
      </div>
      {#if !filteredArtists.length}
        <p class="text-center py-10 text-requiem-muted text-sm">{$t('artists.noMatch',{text:artistFilter})}</p>
      {:else}
        <FastScroll labels={artistLabels} list={artistList} />
        <div class="flex flex-col gap-1" bind:this={artistList}>
          {#each filteredArtists as artist (artist.id)}
            <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
            <div
              class="group flex items-center gap-4 p-3 rounded-xl hover:bg-white/5 transition-all cursor-pointer"
              on:click={() => push({ type: 'artist', id: artist.id, label: artist.name })} tabindex="0" on:keydown={e=>{if(e.target===e.currentTarget && (e.key==='Enter'||e.key===' ')){e.preventDefault();push({ type: 'artist', id: artist.id, label: artist.name });}}}
              role="button"
            >
              {#if artist.coverArt && !noPicture.has(artist.id)}
                <img class="w-12 h-12 rounded-full object-cover shrink-0 bg-requiem-surface"
                     src={coverArtUrl(artist.coverArt, artSize(56, 96, 300))} alt="" loading="lazy"
                     on:error={() => noPicture = new Set(noPicture).add(artist.id)}>
              {:else}
                <span style:background={mobile?artistColor(artist.name||''):undefined} class="artist-avatar w-12 h-12 rounded-full shrink-0 bg-requiem-surface flex items-center justify-center font-semibold text-requiem-muted" aria-hidden="true">{artistInitial(artist.name)}</span>
              {/if}
              <div class="flex-1 min-w-0">
                <p class="font-medium truncate">{artist.name}</p>
                <p class="text-sm text-requiem-muted">{order === 'songs' && artist.songCount ? $t('common.songs', {count: artist.songCount}) : artistCount(artist)}</p>
              </div>
              <i class="ph ph-caret-right text-requiem-muted opacity-0 group-hover:opacity-100 transition-opacity"></i>
            </div>
          {/each}
        </div>
      {/if}
    {/if}
  {:else if mobile && top.type==='album'}
    {#key top.id}<PhoneAlbum id={top.id} title={top.label} on:back={()=>goTo(stack.length-2)}/>{/key}
  {:else if top.type === 'album'}
    <div class="-mx-4 md:-mx-8">
      <PlaylistDetail title={album?.name || top.label} eyebrow={$t('collection.album')} description={album?.artist || ''} meta={$t('common.songs',{count:songs.length})}
        covers={album ? albumEntry(album).covers : []} variant="plain" thumbs={false} rows={songs.map(localRow)}
        on:back={() => goTo(stack.length - 2)}><div slot="empty"><p>{$t('artists.albumEmpty')}</p></div></PlaylistDetail>
    </div>
  {/if}
</div>

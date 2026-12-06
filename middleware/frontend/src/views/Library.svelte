<script>
  import MaterialIcon from '../components/MaterialIcon.svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import PhoneSongControls from '../components/PhoneSongControls.svelte';
  import {mobile} from '../lib/native.js';
  import {songLabels} from '../lib/fastScroll.js';
  import { library as libApi } from '../lib/api.js';
  import { playList } from '../lib/stores/playerStore.js';
  import ShuffleToggle from '../components/ShuffleToggle.svelte';
  import TrackList from '../components/TrackList.svelte';
  import {readPages, appendUnique} from '../lib/songPages.js';

  const SORT_OPTIONS = [
    { key: 'added-desc', label: 'Añadidas recientemente' },
  ];
  const SORT_TOGGLES = [
    { keys: ['title-asc', 'title-desc'],       labels: ['A → Z', 'Z → A'] },
    { keys: ['artist-asc', 'artist-desc'],     labels: ['Artista A → Z', 'Artista Z → A'] },
    { keys: ['duration-asc', 'duration-desc'], labels: ['Mas cortas', 'Mas largas'] },
  ];

  let allSongs = [];
  let filterQuery = '';
  let sortKey = 'added-desc';
  let loading = true;
  let error = '';

  $: filtered = filterQuery
    ? allSongs.filter(s =>
        (s.title || '').toLowerCase().includes(filterQuery.toLowerCase()) ||
        (s.artist || '').toLowerCase().includes(filterQuery.toLowerCase()))
    : allSongs;

  $: sorted = sortSongs(filtered, sortKey);

  function sortSongs(songs, key) {
    const s = [...songs];
    switch (key) {
      case 'title-asc':     s.sort((a, b) => (a.title || '').localeCompare(b.title || '')); break;
      case 'title-desc':    s.sort((a, b) => (b.title || '').localeCompare(a.title || '')); break;
      case 'artist-asc':    s.sort((a, b) => (a.artist || '').localeCompare(b.artist || '') || (a.title || '').localeCompare(b.title || '')); break;
      case 'artist-desc':   s.sort((a, b) => (b.artist || '').localeCompare(a.artist || '') || (a.title || '').localeCompare(b.title || '')); break;
      case 'duration-asc':  s.sort((a, b) => (a.duration || 0) - (b.duration || 0)); break;
      case 'duration-desc': s.sort((a, b) => (b.duration || 0) - (a.duration || 0)); break;
      case 'added-desc':    s.sort((a, b) => (b.created || '').localeCompare(a.created || '')); break;
    }
    return s;
  }

  // The web reads the library a page at a time. On the first load each page shows as it arrives, so the first songs
  // can be played at once; search, order and Play cover the whole collection once the rest is in. A refresh keeps the
  // list on screen (and its selection) until the new one is whole. The app has its own native list.
  let loadingMore = false, moreError = '', resumeAt = null, generation = 0, whole = Promise.resolve();
  const fetchPage = async (offset, size) =>
    (await libApi('search3', { query: ' ', songCount: size, songOffset: offset, artistCount: 0, albumCount: 0 })).searchResult3?.song || [];

  async function load(refresh=false) {
    const mine = ++generation;
    error = ''; moreError = ''; resumeAt = null;
    if (mobile) {
      loading = true;
      try { allSongs = (await mobile.librarySongs({refresh: refresh === true})).songs; }
      catch (e) { error = e.message; }
      finally { loading = false; }
      return;
    }
    const progressive = !allSongs.length;
    loading = progressive; loadingMore = false;
    let fresh = [];
    whole = readPages(fetchPage, {alive: () => mine === generation, onPage: batch => {
      fresh = appendUnique(fresh, batch);
      if (progressive) { allSongs = fresh; loading = false; loadingMore = true; }
    }}).then(result => {
      if (result.cancelled) return;
      loading = false; loadingMore = false;
      if (!result.error) { allSongs = fresh; return; }
      if (!progressive) { moreError = `No se pudo actualizar la lista. ${result.error.message}`; return; }
      if (!fresh.length) { error = result.error.message; return; }
      moreError = `Faltan canciones por cargar (${fresh.length} cargadas). ${result.error.message}`; resumeAt = result.offset;
    });
    return whole;
  }

  // Goes on from the page that failed, adding to the songs already shown.
  function resume() {
    if (resumeAt === null) return load();
    const mine = ++generation, from = resumeAt;
    moreError = ''; resumeAt = null; loadingMore = true;
    whole = readPages(fetchPage, {from, alive: () => mine === generation, onPage: batch => { allSongs = appendUnique(allSongs, batch); }})
      .then(result => {
        if (result.cancelled) return;
        loadingMore = false;
        if (result.error) { moreError = `Faltan canciones por cargar (${allSongs.length} cargadas). ${result.error.message}`; resumeAt = result.offset; }
      });
  }

  // Play (and shuffle) take the whole collection: while it is still loading they wait for it.
  let waitingToPlay = false;
  async function playAll() {
    if (loadingMore) { waitingToPlay = true; await whole; waitingToPlay = false; }
    playList(sorted);
  }

  load();

  function setSortKey(key) { sortKey = key; }
  function toggleSort(keys) {
    const idx = keys.indexOf(sortKey);
    sortKey = idx === -1 ? keys[0] : keys[(idx + 1) % keys.length];
  }
</script>
<svelte:window on:requiem-library-changed={load}/>

<div use:pullRefresh={()=>load(true)} class="phone-tracks songs-pane w-full max-w-5xl mx-auto p-4 md:p-8">
  {#if mobile}<PhoneSongControls bind:filterQuery bind:sortKey songs={sorted} placeholder="Buscar en tus canciones…"/>
  {:else}

  <div class="flex items-center gap-2 mb-3">
    <div class="relative flex-1 min-w-0">
      <span aria-hidden="true" class="absolute left-4 top-1/2 -translate-y-1/2 text-requiem-muted"><MaterialIcon name="search" size={20} /></span>
      <input
        type="text"
        bind:value={filterQuery}
        placeholder="Buscar en tus canciones…"
        class="w-full bg-requiem-surface text-requiem-text placeholder-requiem-muted rounded-xl py-2.5 pl-11 pr-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 border border-white/10 text-sm"
      >
    </div>
    {#if sorted.length}
      <button on:click={playAll} disabled={waitingToPlay} class="shrink-0 flex items-center gap-1.5 px-4 py-2 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg text-sm font-semibold rounded-xl transition-colors">
        <i class="ph-fill ph-play text-sm"></i> {waitingToPlay ? 'Cargando…' : 'Reproducir'}
      </button>
      <ShuffleToggle />
    {/if}
  </div>

  <div class="flex items-center gap-2 overflow-x-auto no-scrollbar pb-1 mb-3">
    {#each SORT_OPTIONS as opt}
      <button
        on:click={() => setSortKey(opt.key)}
        class="shrink-0 px-3 py-1.5 rounded-lg text-xs font-medium transition-colors {sortKey === opt.key ? 'bg-requiem-accent text-requiem-bg' : 'bg-white/5 text-requiem-muted hover:bg-white/10 hover:text-requiem-text'}"
      >{opt.label}</button>
    {/each}
    {#each SORT_TOGGLES as tog}
      {@const activeIdx = tog.keys.indexOf(sortKey)}
      {@const isActive = activeIdx !== -1}
      <button
        on:click={() => toggleSort(tog.keys)}
        class="shrink-0 flex items-center px-3 py-1.5 rounded-lg text-xs font-medium transition-colors {isActive ? 'bg-requiem-accent text-requiem-bg' : 'bg-white/5 text-requiem-muted hover:bg-white/10 hover:text-requiem-text'}"
      >
        {isActive ? tog.labels[activeIdx] : tog.labels[0]}
        {#if isActive}
          <i class="ph {activeIdx === 0 ? 'ph-caret-up' : 'ph-caret-down'} text-[9px] ml-0.5"></i>
        {/if}
      </button>
    {/each}
  </div>

  {/if}
  {#if loadingMore}<p class="px-1 mb-2 text-xs text-requiem-muted" role="status">Cargando canciones… {allSongs.length} por ahora. La búsqueda y el orden abarcan toda la biblioteca al terminar.</p>{/if}
  {#if moreError}
    <div class="flex items-start gap-3 mb-3 p-3 rounded-lg bg-red-500/10 text-sm text-red-200" role="alert">
      <p class="flex-1">{moreError}</p>
      <button on:click={resume} class="shrink-0 px-3 py-1.5 bg-white/10 hover:bg-white/20 rounded-lg text-xs font-medium text-white transition-colors">Reintentar</button>
    </div>
  {/if}
  <!-- Only the first load shows the spinner: a refresh keeps the list, and its selection, on screen. -->
  {#if loading && !allSongs.length}
    <div class="flex items-center justify-center py-20 opacity-50">
      <i class="ph ph-circle-notch text-4xl animate-spin-slow"></i>
    </div>
  {:else if error}
    <div class="flex flex-col items-center justify-center py-20 text-red-400">
      <i class="ph ph-warning-circle text-5xl mb-4"></i>
      <p>{error}</p>
    </div>
  {:else if !allSongs.length}
    <div class="flex flex-col items-center justify-center py-20 opacity-50">
      <i class="ph ph-music-notes text-6xl mb-4"></i>
      <p class="text-lg">Tu biblioteca esta vacia.</p>
      <p class="text-sm mt-1">Busca una cancion y descargala para empezar.</p>
    </div>
  {:else}
    <TrackList artLeast={300} songs={sorted} scrollLabels={songLabels(sorted, sortKey)} tools={false} onRefresh={load} />
  {/if}
</div>

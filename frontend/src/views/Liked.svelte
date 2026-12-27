<script>
  import {t,tr} from '../lib/i18n.js';
  import MaterialIcon from '../components/MaterialIcon.svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import PhoneSongControls from '../components/PhoneSongControls.svelte';
  import {mobile} from '../lib/native.js';
  import {createEventDispatcher} from 'svelte';
  const dispatch=createEventDispatcher();
  let searching=false;
  function leave(){if(searching){searching=false;filterQuery='';}else dispatch('back');}
  import {songLabels} from '../lib/fastScroll.js';
  import { library as libApi } from '../lib/api.js';
  import { playList } from '../lib/stores/playerStore.js';
  import ShuffleToggle from '../components/ShuffleToggle.svelte';
  import TrackList from '../components/TrackList.svelte';
  import KeepButton from '../components/KeepButton.svelte';
  import {desktop} from '../lib/native.js';

  const SORT_OPTIONS = [
    { key: 'added-desc', label: 'songs.recent' },
  ];
  const SORT_TOGGLES = [
    { keys: ['title-asc', 'title-desc'],       labels: ['A → Z', 'Z → A'] },
    { keys: ['artist-asc', 'artist-desc'],     labels: ['songs.artistAZ', 'songs.artistZA'] },
    { keys: ['duration-asc', 'duration-desc'], labels: ['songs.shortest', 'songs.longest'] },
  ];

  let songs = [];
  let filterQuery = '';
  let sortKey = 'added-desc';
  let loading = true;
  let error = '';

  $: filtered = filterQuery
    ? songs.filter(s =>
        (s.title || '').toLowerCase().includes(filterQuery.toLowerCase()) ||
        (s.artist || '').toLowerCase().includes(filterQuery.toLowerCase()))
    : songs;

  $: sorted = sortSongs(filtered, sortKey);

  function sortSongs(list, key) {
    const s = [...list];
    switch (key) {
      case 'title-asc':     s.sort((a, b) => (a.title || '').localeCompare(b.title || '')); break;
      case 'title-desc':    s.sort((a, b) => (b.title || '').localeCompare(a.title || '')); break;
      case 'artist-asc':    s.sort((a, b) => (a.artist || '').localeCompare(b.artist || '') || (a.title || '').localeCompare(b.title || '')); break;
      case 'artist-desc':   s.sort((a, b) => (b.artist || '').localeCompare(a.artist || '') || (a.title || '').localeCompare(b.title || '')); break;
      case 'duration-asc':  s.sort((a, b) => (a.duration || 0) - (b.duration || 0)); break;
      case 'duration-desc': s.sort((a, b) => (b.duration || 0) - (a.duration || 0)); break;
      case 'added-desc':    s.sort((a, b) => (b.starred || '').localeCompare(a.starred || '')); break;
    }
    return s;
  }

  function setSortKey(key) { sortKey = key; }
  function toggleSort(keys) {
    const idx = keys.indexOf(sortKey);
    sortKey = idx === -1 ? keys[0] : keys[(idx + 1) % keys.length];
  }

  async function load() {
    loading = true;
    error = '';
    try {
      const r = await libApi('getStarred2');
      songs = r.starred2?.song || [];
      desktop?.kept.seen('liked:liked', songs);
    } catch (e) {
      error = e.message;
    } finally {
      loading = false;
    }
  }

  load();
</script>

<div use:pullRefresh={load} class="phone-tracks likes-pane w-full max-w-5xl mx-auto p-4 md:p-8">
  {#if mobile}
    <header class="phone-toolbar"><button class="phone-back" data-phone-back data-back aria-label={$t('common.return')} on:click={leave}><img src="/requiem-192.png" width="32" height="32" alt=""></button><h1>{$t('liked.title')}</h1><button class="phone-back" aria-label={$t('liked.search')} on:click={()=>searching=!searching}><MaterialIcon name="search" /></button></header>
    {#if songs.length || searching}<PhoneSongControls bind:filterQuery bind:sortKey songs={sorted} placeholder={$t('liked.filter')} search={searching}/>{/if}
  {:else}
  <h2 class="font-london text-3xl pl-1 mb-4">{$t('liked.title')}</h2>

  {#if songs.length || loading}
    <div class="flex items-center gap-2 mb-3">
      <div class="relative flex-1 min-w-0">
        <span aria-hidden="true" class="absolute left-4 top-1/2 -translate-y-1/2 text-requiem-muted"><MaterialIcon name="search" size={20} /></span>
        <input
          type="text"
          bind:value={filterQuery}
          placeholder={$t('liked.filter')}
          class="w-full bg-requiem-surface text-requiem-text placeholder-requiem-muted rounded-xl py-2.5 pl-11 pr-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 border border-white/10 text-sm"
        >
      </div>
      {#if sorted.length}
        <button on:click={() => playList(sorted)} class="shrink-0 flex items-center gap-1.5 px-4 py-2 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg text-sm font-semibold rounded-xl transition-colors">
          <i class="ph-fill ph-play text-sm"></i> Reproducir
        </button>
        <ShuffleToggle />
        {#if desktop}<KeepButton icon kind="liked" id="liked" title={$t('liked.title')} {songs} />{/if}
      {/if}
    </div>

    <div class="flex items-center gap-2 overflow-x-auto no-scrollbar pb-1 mb-3">
      {#each SORT_OPTIONS as opt}
        <button
          on:click={() => setSortKey(opt.key)}
          class="shrink-0 px-3 py-1.5 rounded-lg text-xs font-medium transition-colors {sortKey === opt.key ? 'bg-requiem-accent text-requiem-bg' : 'bg-white/5 text-requiem-muted hover:bg-white/10 hover:text-requiem-text'}"
        >{$t(opt.label)}</button>
      {/each}
      {#each SORT_TOGGLES as tog}
        {@const activeIdx = tog.keys.indexOf(sortKey)}
        {@const isActive = activeIdx !== -1}
        <button
          on:click={() => toggleSort(tog.keys)}
          class="shrink-0 flex items-center px-3 py-1.5 rounded-lg text-xs font-medium transition-colors {isActive ? 'bg-requiem-accent text-requiem-bg' : 'bg-white/5 text-requiem-muted hover:bg-white/10 hover:text-requiem-text'}"
        >
          {$t(isActive ? tog.labels[activeIdx] : tog.labels[0])}
          {#if isActive}
            <i class="ph {activeIdx === 0 ? 'ph-caret-up' : 'ph-caret-down'} text-[9px] ml-0.5"></i>
          {/if}
        </button>
      {/each}
    </div>
  {/if}

  {/if}
  <!-- Only the first load shows the spinner: a refresh keeps the list, and its selection, on screen. -->
  {#if loading && !songs.length}
    <div class="flex items-center justify-center py-20 opacity-50">
      <i class="ph ph-circle-notch text-4xl animate-spin-slow"></i>
    </div>
  {:else if error}
    <div class="flex flex-col items-center justify-center py-20 text-red-400">
      <i class="ph ph-warning-circle text-5xl mb-4"></i>
      <p>{error}</p>
    </div>
  {:else if !songs.length && mobile}
    <p class="phone-empty">{$t('liked.empty')}</p>
  {:else if !songs.length}
    <div class="flex flex-col items-center justify-center py-20 opacity-50">
      <i class="ph ph-heart text-6xl mb-4"></i>
      <p class="text-lg">{$t('liked.emptyDot')}</p>
      <p class="text-sm mt-1">{$t('liked.hint')}</p>
    </div>
  {:else}
    <TrackList artLeast={300} songs={sorted} scrollLabels={songLabels(sorted, sortKey)} tools={false} allStarred={true} onRefresh={load} />
  {/if}
</div>

<script>
  import {sure} from '../lib/ask.js';
  import {t,tr} from '../lib/i18n.js';
  import {artSize} from '../lib/api.js';
  import NowPlayingMark from './NowPlayingMark.svelte';
  import NowPlayingBars from './NowPlayingBars.svelte';
  /** The smallest cover the Kotlin screen asks for here: 128 in playlists, 300 in Biblioteca. */
  export let artLeast = 128;
  // An album shows its cover once in its header: its rows carry the track number instead of a thumbnail.
  export let thumbs = true;
  // What pressing a row plays, when it is not the list from that song (Buscar plays only the song pressed).
  export let onPlay = null;
  import {swipeRow} from '../lib/swipeRow.js';
  import {songDownloads,serverDownloads} from '../lib/stores/playerStore.js';
  import {slideToQueue} from '../lib/queueNotice.js';
  import {isExternal,sameSong} from '../lib/externalSongs.js';
  import {downloadRow} from '../lib/jobs.js';
  import {desktop,mobile} from '../lib/native.js';
  import KeepButton from './KeepButton.svelte';
  import FastScroll from './FastScroll.svelte';
  import {songLabels} from '../lib/fastScroll.js';
  import ShuffleToggle from './ShuffleToggle.svelte';
  import {
    currentTrack, currentIndex, queue, playing,
    playQueue, togglePlayPause, shuffleOn, firstShuffled,
    trackArtUrl,
  } from '../lib/stores/playerStore.js';
  import { library as libApi, deleteTrack as apiDeleteTrack, coverArtUrl, streamUrl } from '../lib/api.js';
  import { fmtDuration } from '../lib/util.js';
  import { songMenu } from '../lib/trackActions.js';
  import { showPlaylistPicker } from '../lib/stores/playlistPickerStore.js';
  import {replaceLocal} from '../lib/playlistEdits.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import Marquee from './Marquee.svelte';
  import MaterialIcon from './MaterialIcon.svelte';
  import {matchesSearch} from '../lib/textSearch.js';
  import {deleteConfirm, deleteEach, deleteSummary, pendingPositions} from '../lib/bulkDelete.js';

  export let songs = [];
  export let allStarred = false;
  export let playlistId = null;
  /** 'local' (Navidrome) or 'mixed': how the queue remembers where the songs came from. */
  export let playlistKind = 'local';
  /** For a mixed list, the entries its rows add to the song menu (move, remove); `null` for the usual ones. */
  export let rowMenu = null;
  export let onRefresh = null;
  /** What the computer app keeps with its button: {kind,id,title,subtitle,cover}. A playlist says it by itself. */
  export let keep = null;

  export let playlistName = '';
  /** Fast-scroll labels for `songs` as given (the parent's order); without them, the playlist's position. */
  export let scrollLabels = null;
  /** False when the screen above already has its own search, order and play controls (Canciones, favoritos). */
  export let tools = true;
  /** False where favourites are only in the song menu: the phone's lists, albums, artists and search. */
  export let heart = true;
  let listEl;
  $: labels = sort !== 'original' ? songLabels(rows.map(r => r.song), sort)
    : scrollLabels && rows.length === songs.length ? scrollLabels : rows.map(r => String(r.i + 1));
  export let toolsOpen=false;
  /** The search and order of the list; the phone playlist screen sets them from its own search bar. */
  export let filter='', sort='original';
  let touchStart=null;
  const keptMusic=desktop?.kept.state;
  // One statement for search and order, so going back to the list's own order really restores it.
  $: rows=sortRows(songs.map((song,i)=>({song,i})).filter(({song})=>matchesSearch(filter,song.title,song.artist,song.album)),sort);
  // Rows are drawn in steps of 300 as the end comes near: a library of thousands opens at once instead of
  // building every row first. A new search or order starts again from the top; songs still arriving only add.
  const ROW_STEP = 300;
  let shownRows = ROW_STEP;
  $: filter, sort, shownRows = ROW_STEP;
  $: drawn = rows.length > shownRows ? rows.slice(0, shownRows) : rows;
  const revealRow = index => { if (index >= shownRows) shownRows = index + ROW_STEP; };
  function nearEnd(node) {
    if (typeof IntersectionObserver === 'undefined') { shownRows = Infinity; return {}; }
    const watch = new IntersectionObserver(entries => { if (entries.some(e => e.isIntersecting)) shownRows += ROW_STEP; },
      {root: document.getElementById('view'), rootMargin: '1500px 0px'});
    watch.observe(node);
    return {destroy: () => watch.disconnect()};
  }
  function sortRows(list,key){return key==='original'?list:[...list].sort((a,b)=>String(a.song[key]||'').localeCompare(String(b.song[key]||'')));}
  function reveal(e){if(touchStart!==null && e.changedTouches[0].clientY-touchStart>55)toolsOpen=true;touchStart=null;}
  let selectMode = false;
  let selected = new Set();
  let starredOverrides = {};

  // A new list clears the selection, except the songs a bulk delete could not remove: found again by id.
  let pendingIds = null, deleteProblem = '', deleting = false;
  $: songs, songsChanged();
  function songsChanged() {
    if (pendingIds) {
      const again = pendingPositions(songs, pendingIds);
      if (again.size) { selectMode = true; selected = again; return; }
    }
    resetSelect();
  }
  function resetSelect() { selectMode = false; selected = new Set(); pendingIds = null; deleteProblem = ''; }

  function isStarred(song) {
    return song.id in starredOverrides ? starredOverrides[song.id] : (allStarred || !!song.starred);
  }

  async function toggleStar(song, e) {
    e?.stopPropagation();
    const was = isStarred(song);
    starredOverrides = { ...starredOverrides, [song.id]: !was };
    try {
      await libApi(was ? 'unstar' : 'star', { id: song.id });
    } catch {
      starredOverrides = { ...starredOverrides, [song.id]: was };
    }
  }

  // With shuffle on, Play starts from a random song of the list (as in the app); in order otherwise.
  export function playFromHeader() {
    const i = $shuffleOn ? firstShuffled(songs.length) : 0;
    handleRowClick({}, songs[i], i);
  }

  function handleRowClick(e, song, i) {
    if (selectMode) {
      toggleSelect(i);
      return;
    }
    if (onPlay) { onPlay(song, i); return; }
    if ($currentTrack?.id === song.id && $currentIndex === i && $queue.length === songs.length && $queue.every((t,n)=>t.id===songs[n].id) && (!playlistId || $currentTrack?._playlist?.id===playlistId)) {
      togglePlayPause();
      return;
    }
    playQueue(songs.map(t=>playlistId?{...t,_playlist:{kind:playlistKind,id:playlistId},...(playlistKind==='mixed'?{_from:playlistName}:{})}:t), i);
  }

  function toggleSelect(i) {
    const s = new Set(selected);
    if (s.has(i)) s.delete(i); else s.add(i);
    selected = s;
  }

  function enterSelectMode(i = null) {
    selectMode = true;
    selected = i !== null ? new Set([i]) : new Set();
  }
  function exitSelectMode() { resetSelect(); }


  // Says what went and keeps the failed songs selected; Reintentar sends only those again.
  async function bulkDelete(targets = songs.filter((_, i) => selected.has(i))) {
    if (!targets.length || deleting || !await sure(deleteConfirm(new Set(targets.map(s => s.id)).size), tr('common.remove'))) return;
    deleting = true;
    const result = await deleteEach(targets, apiDeleteTrack);
    deleting = false;
    if (!result.failed.length) { exitSelectMode(); showToast(deleteSummary(result), 'success'); }
    else {
      pendingIds = new Set(result.failed.map(f => f.song.id));
      deleteProblem = deleteSummary(result);
      selected = pendingPositions(songs, pendingIds);
    }
    if (result.deleted.length) onRefresh?.();
  }
  const retryDelete = () => bulkDelete(songs.filter(song => pendingIds?.has(song.id)));

  async function removePositions(indices){
    try{await replaceLocal(playlistId,songs.map(s=>s.id),songs.filter((_,i)=>!indices.has(i)).map(s=>s.id));exitSelectMode();onRefresh?.();}
    catch(e){showToast(e.message);}
  }
  async function bulkRemoveFromPlaylist(){await removePositions(selected);}

  let downloadOpen=false;
  function openDots(e, song, i) {
    e.stopPropagation();
    if (rowMenu || isExternal(song)) { void songMenu(e.currentTarget, song, {extra: rowMenu?.(song, i) ?? [], onChange: () => onRefresh?.()}); return; }
    const deleteFile = async () => {
      if (!await sure(tr('player.deleteConfirm', {title: song.title}), tr('common.remove'))) return;
      try { await apiDeleteTrack(song.id); onRefresh?.(); }
      catch (err) { showToast(tr('player.deleteFailed', {error: err.message}), 'error'); }
    };
    // Removing from a list never deletes the file; deleting the file is a separate, confirmed action.
    const remove = playlistId ? [{ label: tr('tracks.removeHere'), icon: 'ph ph-minus-circle', micon: mobile ? 'remove_circle_outline' : null, action: () => removePositions(new Set([i])) }] : [];
    void songMenu(e.currentTarget, {...song, starred: isStarred(song) ? (song.starred || true) : undefined}, {
      onChange: () => onRefresh?.(),
      // On the phone, the entries the app's song rows add, without the desktop's selection.
      extra: mobile ? [...remove, null, { label: tr('player.deleteFile'), micon: 'delete', danger: true, action: deleteFile }] : [
        { label: tr('tracks.select'), icon: 'ph ph-check-square', action: () => enterSelectMode(i) },
        ...remove,
        null,
        { label: tr('player.deleteFile'), icon: 'ph ph-trash', danger: true, action: deleteFile },
      ],
    });
  }

</script>

{#if tools || toolsOpen}<div role="group" aria-label={$t('tracks.controls')} class="playlist-tools" on:touchstart={e=>touchStart=e.touches[0].clientY} on:touchend={reveal}>
  {#if toolsOpen}<div class="actions"><input aria-label={$t('tracks.filter')} placeholder={$t('tracks.filter')} bind:value={filter}><label>{$t('tracks.sort')} <select bind:value={sort}><option value="original">{$t('tracks.original')}</option><option value="title">{$t('tracks.byTitle')}</option><option value="artist">{$t('tracks.byArtist')}</option></select></label></div>{/if}
  {#if tools}
  {#if playlistName}<h2 class="text-3xl font-semibold my-4">{playlistName}</h2>{/if}
  <div class="actions"><span>{$t('common.songs',{count:songs.length})}</span><button aria-expanded={toolsOpen} on:click={()=>toolsOpen=!toolsOpen}>{$t('tracks.searchSort')}</button>
  <button class="playlist-play" disabled={!songs.length} on:click={playFromHeader}>{$t('tracks.play')}</button>
  <ShuffleToggle size="sm" />{#if desktop}<KeepButton {songs} {...(keep||{kind:'playlist',id:playlistId,title:playlistName})} />{:else if !mobile}<button disabled={!songs.length} aria-expanded={downloadOpen} on:click={()=>downloadOpen=!downloadOpen}>{$t('tracks.download')}</button>{/if}</div>
  {/if}
  {#if downloadOpen}<section aria-label={$t('tracks.downloadSongs')} class="music-card max-h-56 overflow-auto"><p>{$t('tracks.downloadHint')}</p>{#each songs as song,i}<a class="block p-3" href={streamUrl(song.id)} download={song.title}>{i+1}. {$t('tracks.downloadOne',{title:song.title})}</a>{/each}</section>{/if}
</div>{/if}

{#if selectMode}
  <div class="flex items-center gap-2 pb-2 px-1 overflow-x-auto no-scrollbar flex-nowrap">
    <span class="text-sm text-requiem-muted mr-1">{$t('tracks.selected',{count:selected.size})}</span>
    <button
      on:click={() => showPlaylistPicker(songs.filter((_,i)=>selected.has(i)), exitSelectMode)}
      disabled={selected.size === 0}
      class="flex items-center gap-1.5 px-3 py-1.5 bg-white/10 hover:bg-white/20 rounded-lg text-xs font-medium transition-colors disabled:opacity-40"
    >
      <i aria-hidden="true" class="ph ph-music-notes-plus text-sm"></i> {$t('track.addPlaylist')}
    </button>
    {#if playlistId}
      <button
        on:click={bulkRemoveFromPlaylist}
        disabled={selected.size === 0}
        class="flex items-center gap-1.5 px-3 py-1.5 bg-white/10 hover:bg-white/20 rounded-lg text-xs font-medium transition-colors disabled:opacity-40"
      >
        <i aria-hidden="true" class="ph ph-minus-circle text-sm"></i> {$t('tracks.removeFromPlaylist')}
      </button>
    {/if}
    <button
      on:click={() => bulkDelete()}
      disabled={selected.size === 0 || deleting}
      title={$t('tracks.deleteHint')} 
      class="flex items-center gap-1.5 px-3 py-1.5 bg-red-500/20 hover:bg-red-500/30 text-red-400 rounded-lg text-xs font-medium transition-colors disabled:opacity-40"
    >
      <i aria-hidden="true" class="ph ph-trash text-sm"></i> {$t(deleting ? 'tracks.deleting' : 'tracks.deleteFiles')}
    </button>
    <button
      on:click={exitSelectMode}
      class="ml-auto flex items-center gap-1.5 px-3 py-1.5 bg-white/5 hover:bg-white/10 rounded-lg text-xs font-medium transition-colors"
    >{$t('common.cancel')}</button>
  </div>
  {#if deleteProblem}
    <div role="alert" class="flex items-start gap-3 mb-2 mx-1 p-3 rounded-lg bg-red-500/10 text-sm text-red-200">
      <p class="flex-1">{deleteProblem}</p>
      <button on:click={retryDelete} disabled={deleting} class="shrink-0 px-3 py-1.5 bg-white/10 hover:bg-white/20 rounded-lg text-xs font-medium text-white transition-colors disabled:opacity-40">{$t('common.retry')}</button>
    </div>
  {/if}
{/if}

<!-- Track rows -->
<FastScroll {labels} list={listEl} reveal={revealRow} />
<div class="flex flex-col gap-1" bind:this={listEl}>
  {#each drawn as {song,i} (i)}
    {@const isActive = sameSong($currentTrack, song)}
    {@const saving = isExternal(song) && $serverDownloads[song._musicTrack.source_id]}
    {@const starred = song.id in starredOverrides ? starredOverrides[song.id] : (allStarred || !!song.starred)}
    <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
    <div
      class="track-row group flex items-center gap-3 p-3 rounded-xl hover:bg-white/5 transition-all cursor-pointer"
      use:swipeRow={{enabled:!selectMode,mouse:!mobile,commit:()=>slideToQueue(song)}} style:touch-action='pan-y'
      on:click={e => handleRowClick(e, song, i)}
      role="button" tabindex="0" aria-label={$t('home.play',{name:song.title})}
      on:keydown={e=>{if(e.target===e.currentTarget && ['Enter',' '].includes(e.key)){e.preventDefault();handleRowClick(e,song,i);}}}
    >
      <!-- Checkbox (select mode) -->
      {#if selectMode}
        <div class="shrink-0 w-5 flex items-center justify-center">
          <input
            type="checkbox"
            checked={selected.has(i)}
            on:change={() => toggleSelect(i)}
            on:click|stopPropagation
            class="w-4 h-4 rounded-sm accent-requiem-accent cursor-pointer"
          >
        </div>
      {/if}

      {#if !thumbs}
        <!-- Track number / now-playing indicator, in the place of the thumbnail -->
        <div class="track-number shrink-0 w-8 h-12 grid place-items-center text-sm tabular-nums text-requiem-muted">
          {#if isActive}<NowPlayingBars height={14} />{:else if mobile}<span>{song.track || i + 1}</span>{:else}<span class="group-hover:hidden">{song.track || i + 1}</span><i aria-hidden="true" class="ph-fill ph-play hidden group-hover:block text-white"></i>{/if}
        </div>
      {:else}
      <!-- Art / now-playing indicator -->
      <div class="track-cover relative w-12 h-12 rounded-md overflow-hidden shrink-0 bg-requiem-surface">
        <span aria-hidden="true" class="absolute inset-0 grid place-items-center text-requiem-accent text-2xl">♫</span>{#if trackArtUrl(song, artSize(52, 64, artLeast))}<img src={trackArtUrl(song, artSize(52, 64, artLeast))} alt="" loading="lazy" referrerpolicy="no-referrer" class="relative w-full h-full object-cover" on:error={e=>e.currentTarget.style.visibility='hidden'}>{/if}
        {#if mobile}
          <!-- The phone: SongRow's veil with only the bars or GraphicEq, no play/pause. -->
          {#if isActive}<NowPlayingMark playing={$playing} />{/if}
        {:else}
        <!-- Hover play/pause overlay -->
        <div class="absolute inset-0 bg-black/50 opacity-0 group-hover:opacity-100 flex items-center justify-center transition-opacity {isActive ? 'opacity-100' : ''}">
          <i aria-hidden="true" class="ph-fill {isActive && $playing ? 'ph-pause' : 'ph-play'} text-white text-lg pointer-events-none"></i>
        </div>
        <!-- Now-playing animated bars -->
        {#if isActive}
          <div class="absolute inset-0 bg-black/60 flex items-end justify-center gap-[3px] pb-[9px] {$playing ? '' : 'opacity-60'}">
            <span class="block w-[3px] bg-requiem-accent rounded-xs origin-bottom {$playing ? 'animate-bar1' : ''}" style="height:12px"></span>
            <span class="block w-[3px] bg-requiem-accent rounded-xs origin-bottom {$playing ? 'animate-bar2' : ''}" style="height:12px"></span>
            <span class="block w-[3px] bg-requiem-accent rounded-xs origin-bottom {$playing ? 'animate-bar3' : ''}" style="height:12px"></span>
          </div>
        {/if}
        {/if}
      </div>
      {/if}

      <!-- Title / artist -->
      <div class="flex-1 min-w-0 pr-2">
        {#if mobile && $songDownloads[song.id]}<i class="ph ph-download-simple float-right text-requiem-accent" role="img" aria-label={$t($songDownloads[song.id]==='DOWNLOADING'?'tracks.downloadingNow':'tracks.onPhone')}></i>{/if}
        {#if desktop && $keptMusic.songs[song.id]==='done'}<i class="ph ph-check-circle float-right text-requiem-accent" role="img" title={$t('kept.here')} aria-label={$t('kept.here')}></i>{/if}
        <Marquee text={song.title ?? '—'} cls="font-medium" />
        <Marquee text={(saving?downloadRow(saving).label+' · ':'')+(song.artist??'—')+(mobile?'':' · '+fmtDuration(song.duration))} cls="text-sm text-requiem-muted" />
      </div>

      <!-- Star button -->
      {#if heart && !isExternal(song)}
      <button
        class="w-9 h-9 rounded-full flex items-center justify-center hover:bg-white/10 transition-all opacity-100 md:opacity-0 group-hover:opacity-100 shrink-0"
        title={$t(starred ? 'track.unfavourite' : 'track.favourite')}
        on:click={e => toggleStar(song, e)}
      >
        <i aria-hidden="true" class="{starred ? 'ph-fill ph-heart text-requiem-accent' : 'ph ph-heart text-requiem-muted'} text-lg pointer-events-none"></i>
      </button>
      {/if}

      <!-- Dots menu button: on the phone the app's MoreVert in a 48 dp touch target. -->
      {#if mobile}
        <button class="phone-dots" aria-label={$t('search.options',{title:song.title})} on:click={e => openDots(e, song, i)}><MaterialIcon name="more_vert" /></button>
      {:else}
      <button
        class="w-9 h-9 rounded-full flex items-center justify-center hover:bg-white/10 transition-all opacity-100 md:opacity-0 group-hover:opacity-100 shrink-0"
        title={$t('tracks.songOptions')} aria-label={$t('search.options',{title:song.title})}
        on:click={e => openDots(e, song, i)}
      >
        <i aria-hidden="true" class="ph ph-dots-three-vertical text-requiem-muted text-lg pointer-events-none"></i>
      </button>
      {/if}
    </div>
  {/each}
</div>
<!-- Outside the list, whose children are only rows: re-made at every step so it fires again if still in view. -->
{#if rows.length > shownRows}{#key shownRows}<div use:nearEnd aria-hidden="true" class="h-px"></div>{/key}{/if}

<style>
.phone-dots{width:48px;height:48px;margin:-4px -8px -4px 0;display:grid;place-items:center;flex:none;border-radius:50%;color:#eeeeee99}
.playlist-tools{margin:1rem 0 1.25rem}.playlist-tools .actions{display:flex;flex-wrap:wrap;align-items:center;gap:.65rem;margin:.8rem 0}.playlist-tools button{padding:.65rem 1rem;border:1px solid #ffffff30;border-radius:2rem;min-height:44px;background:#ffffff08}.playlist-tools button:hover{background:#ffffff16}.playlist-tools button.playlist-play{background:#c4a3ff;color:#18101f;border-color:#c4a3ff;font-weight:650}.playlist-tools button:disabled{opacity:.45}.playlist-tools input,.playlist-tools select{border:1px solid #ffffff30;border-radius:.6rem;padding:.65rem;background:#211c29;max-width:100%}.playlist-tools label{display:flex;gap:.5rem;align-items:center}.playlist-tools .actions>span{color:#aaa3b3;margin-right:.5rem}.playlist-tools .music-card{padding:1rem;border:1px solid #ffffff20;border-radius:.8rem;margin:1rem 0}
</style>

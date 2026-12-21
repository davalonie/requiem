<script>
  import {t,tr} from '../lib/i18n.js';
  import {releaseType} from '../lib/releases.js';
  import { createEventDispatcher, onMount } from 'svelte';
  import { getAlbum, download as downloadApi } from '../lib/api.js';
  import {toQueueTrack} from '../lib/homelab.js';
  import {mobile} from '../lib/native.js';
  import {downloadRow} from '../lib/jobs.js';
  import { serverDownloads, playPreviewTrack, addToQueue } from '../lib/stores/playerStore.js';
  import {swipeRow} from '../lib/swipeRow.js';
  import {queuedNotice} from '../lib/queueNotice.js';
  import { fmtDuration } from '../lib/util.js';
  import { trackJob } from '../lib/jobs.js';
  import { showToast } from '../lib/stores/toastStore.js';
  import DownloadDialog from './DownloadDialog.svelte';

  export let browseId = '';
  export let source = 'youtube_music';

  const dispatch = createEventDispatcher();

  let album = null;
  let loading = true;
  let error = '';
  let downloadingAll = false;
  let duplicates = new Set();

  let dlOpen = false;
  let dlVideoId = '';
  let dlArtist = '';
  let dlTitle = '';
  let dlAlbum = '';

  onMount(async () => {
    try {
      album = await getAlbum(browseId);
    } catch (e) {
      error = e.message;
    } finally {
      loading = false;
    }
  });

  function openDownload(track) {
    dlVideoId = track.videoId;
    dlArtist = track.artist;
    dlTitle = track.title;
    dlAlbum = album?.title || '';
    dlOpen = true;
  }

  function playPreview(track) {
    playPreviewTrack(queueTrack(track));
  }
  function queueTrack(track) {
    return toQueueTrack({source:'youtube',source_id:track.videoId,title:track.title,
      artist:track.artist || album?.artist || tr('search.unknown'),album:album?.title || '',duration:track.duration || null}, album?.thumbnail);
  }
  // On the phone a row slides right to queue the song, as in every list of the app.
  const queueSong=track=>{const t=queueTrack(track);void queuedNotice(addToQueue(t),t);};

  async function downloadAlbum() {
    if (!album?.tracks?.length || downloadingAll) return;
    downloadingAll = true;
    showToast(tr('album.downloading', {title: album.title, songs: tr('common.songs', {count: album.tracks.length})}), 'info');
    try {
      for (const t of album.tracks) {
        if(mobile && downloadRow($serverDownloads[t.videoId],duplicates.has(t.videoId)).disabled)continue;
        try {
          const { jobId } = await downloadApi(t.videoId, t.artist, t.title, source, album.title);
          trackJob(jobId, t.artist, t.title);
        } catch (e) {
          if(mobile && e.status===409 && e.detail==='already in library'){
            duplicates=new Set([...duplicates,t.videoId]);continue;
          }
          showToast(tr('album.failed', {title: t.title, error: e.message}), 'error');
        }
      }
    } finally {
      downloadingAll = false;
    }
  }
</script>

<div class="w-full animate-slide-up">
  <!-- Back -->
  <button
    data-phone-back data-back aria-label={$t('common.return')}
    on:click={() => dispatch('back')}
    class="flex items-center gap-2 text-requiem-muted hover:text-requiem-text transition-colors mb-6 group"
  >
    <i class="ph ph-arrow-left text-lg group-hover:-translate-x-0.5 transition-transform"></i>
    <span class="text-sm font-medium">{$t('common.return')}</span>
  </button>

  {#if loading}
    <div class="flex flex-col items-center justify-center py-24 opacity-50">
      <i class="ph ph-circle-notch text-4xl mb-4 animate-spin-slow"></i>
      <p>{$t('album.loading')}</p>
    </div>
  {:else if error}
    <div class="flex flex-col items-center justify-center py-24 text-red-400">
      <i class="ph ph-warning-circle text-5xl mb-4"></i>
      <p>{error}</p>
    </div>
  {:else if album}
    <!-- Album header -->
    <div class="flex gap-6 mb-8 items-end flex-wrap">
      {#if album.thumbnail}
        <img
          src={album.thumbnail}
          alt={album.title}
          class="w-40 h-40 rounded-xl object-cover shadow-2xl shadow-black/40 shrink-0"
          referrerpolicy="no-referrer"
        />
      {/if}
      <div class="min-w-0 flex-1">
        <p class="text-xs uppercase tracking-widest text-requiem-muted mb-1 font-semibold">{album.type ? releaseType(album.type) : $t('collection.album')}</p>
        <h2 class="text-3xl font-bold text-requiem-text mb-1 leading-tight">{album.title}</h2>
        <p class="text-requiem-muted text-sm mb-4">{album.artist}{album.year ? ` · ${album.year}` : ''} · {$t('common.songs',{count:album.tracks?.length || 0})}</p>
        <button
          on:click={downloadAlbum}
          disabled={downloadingAll}
          class="inline-flex items-center gap-2 px-4 py-2 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg font-semibold rounded-full text-sm transition-colors disabled:opacity-60"
        >
          {#if downloadingAll}
            <i class="ph ph-circle-notch animate-spin-slow"></i>
            {$t('album.queuing')}
          {:else}
            <i class="ph-bold ph-download-simple"></i>
            {$t('album.downloadAll')}
          {/if}
        </button>
      </div>
    </div>

    <!-- Track list -->
    <div class="flex flex-col gap-1">
      {#each album.tracks as track, i}
        <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
        <div
          class="group flex items-center gap-4 px-3 py-2.5 rounded-xl hover:bg-white/5 transition-all cursor-pointer"
          use:swipeRow={{enabled:!!mobile,commit:()=>queueSong(track)}} style:touch-action={mobile?'pan-y':null}
          on:click={() => playPreview(track)} tabindex="0" on:keydown={e=>{if(e.target===e.currentTarget && (e.key==='Enter'||e.key===' ')){e.preventDefault();playPreview(track);}}}
          role="button"
        >
          <span class="w-6 text-right text-sm text-requiem-muted shrink-0 tabular-nums group-hover:hidden">{track.trackNumber || i + 1}</span>
          <span class="w-6 shrink-0 hidden group-hover:flex items-center justify-center text-requiem-text">
            <i class="ph-fill ph-play text-sm"></i>
          </span>
          <div class="flex-1 min-w-0">
            <p class="text-sm font-medium text-requiem-text truncate">{track.title}</p>
            {#if track.artist !== album.artist}
              <p class="text-xs text-requiem-muted truncate">{track.artist}</p>
            {/if}
          </div>
          {#if track.duration}
            <span class="text-xs text-requiem-muted tabular-nums shrink-0">{fmtDuration(track.duration)}</span>
          {/if}
          <button
            class="w-8 h-8 rounded-full flex items-center justify-center {mobile ? 'opacity-100' : 'opacity-0 group-hover:opacity-100'} hover:bg-white/10 transition-all text-requiem-muted hover:text-white shrink-0"
            disabled={mobile && downloadRow($serverDownloads[track.videoId],duplicates.has(track.videoId)).disabled}
                title={mobile ? downloadRow($serverDownloads[track.videoId],duplicates.has(track.videoId)).label : $t('dl.download')}
                aria-label={mobile ? downloadRow($serverDownloads[track.videoId],duplicates.has(track.videoId)).label+' '+track.title : $t('album.downloadTrack',{title:track.title})}
            on:click|stopPropagation={() => openDownload(track)}
          >
            <i class="ph {mobile ? downloadRow($serverDownloads[track.videoId],duplicates.has(track.videoId)).icon : 'ph-download-simple'} text-base pointer-events-none"></i>
          </button>
        </div>
      {/each}
    </div>
  {/if}
</div>

<DownloadDialog
  bind:open={dlOpen}
  videoId={dlVideoId}
  bind:artist={dlArtist}
  bind:title={dlTitle}
  bind:album={dlAlbum}
  {source}
  on:download={e => trackJob(e.detail.jobId, e.detail.artist, e.detail.title)}
/>

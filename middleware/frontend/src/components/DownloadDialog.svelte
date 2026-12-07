<script>
  import {t,tr} from '../lib/i18n.js';
  import { createEventDispatcher } from 'svelte';
  import { download as downloadApi } from '../lib/api.js';
  import { showToast } from '../lib/stores/toastStore.js';

  const dispatch = createEventDispatcher();

  export let open = false;
  export let videoId = '';
  export let artist = '';
  export let title = '';
  export let album = '';
  export let source = 'youtube_music';

  let dialogEl;
  let localArtist = '';
  let localTitle = '';
  let localAlbum = '';
  let showDuplicateWarning = false;

  $: if (open) {
    localArtist = artist;
    localTitle = title;
    localAlbum = album;
    showDuplicateWarning = false;
    if (dialogEl) dialogEl.showModal();
  }

  function close() {
    open = false;
    showDuplicateWarning = false;
    dialogEl?.close();
    dispatch('close');
  }

  async function confirm(force = false) {
    const a = localArtist.trim();
    const song = localTitle.trim();
    if (!a || !song) return;
    try {
      const { jobId } = await downloadApi(videoId, a, song, source, localAlbum.trim(), force);
      close();
      dispatch('download', { jobId, artist: a, title: song });
      showToast(tr('dl.started', {title: song}), 'info');
    } catch (e) {
      if (e.status === 409 && e.detail === 'already in library') {
        showDuplicateWarning = true;
      } else {
        close();
        showToast(tr('dl.failed', {error: e.message}), 'error');
      }
    }
  }
</script>

<dialog
  bind:this={dialogEl}
  on:close={close}
  class="bg-requiem-surface text-requiem-text border border-white/10 rounded-2xl p-6 w-[90vw] max-w-md shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-xs"
>
  <h3 class="text-xl font-semibold mb-5 flex items-center gap-2">
    <i class="ph ph-download-simple text-requiem-accent"></i>
    {$t('dl.title')}
  </h3>
  <label class="block mb-4">
    <span class="block text-sm text-requiem-muted mb-1.5 font-medium">{$t('dl.artist')}</span>
    <input
      type="text"
      bind:value={localArtist}
      required
      placeholder={$t('dl.artistExample')}
      class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 transition-all border border-white/10"
    >
  </label>
  <label class="block mb-4">
    <span class="block text-sm text-requiem-muted mb-1.5 font-medium">{$t('dl.song')}</span>
    <input
      type="text"
      bind:value={localTitle}
      required
      placeholder={$t('dl.songExample')}
      class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 transition-all border border-white/10"
    >
  </label>
  <label class="block mb-4">
    <span class="block text-sm text-requiem-muted mb-1.5 font-medium">{$t('dl.album')} <span class="text-requiem-muted/50 font-normal">{$t('dl.optional')}</span></span>
    <input
      type="text"
      bind:value={localAlbum}
      placeholder={$t('dl.albumExample')}
      class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 transition-all border border-white/10"
    >
  </label>
  {#if showDuplicateWarning}
    <div class="mt-4 p-3 bg-yellow-500/10 border border-yellow-500/30 rounded-xl text-sm text-yellow-300">
      <strong>{$t('dl.duplicateTitle')}</strong> {$t('dl.duplicate')}
    </div>
    <div class="flex gap-3 justify-end mt-4">
      <button on:click={close} class="px-5 py-2.5 bg-white/5 hover:bg-white/10 rounded-xl text-sm font-medium transition-colors">{$t('common.cancel')}</button>
      <button on:click={() => confirm(true)} class="px-5 py-2.5 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg rounded-xl text-sm font-semibold transition-colors">{$t('dl.anyway')}</button>
    </div>
  {:else}
    <div class="flex gap-3 justify-end mt-6">
      <button on:click={close} class="px-5 py-2.5 bg-white/5 hover:bg-white/10 rounded-xl text-sm font-medium transition-colors">{$t('common.cancel')}</button>
      <button on:click={() => confirm()} class="px-5 py-2.5 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg rounded-xl text-sm font-semibold transition-colors">{$t('dl.download')}</button>
    </div>
  {/if}
</dialog>

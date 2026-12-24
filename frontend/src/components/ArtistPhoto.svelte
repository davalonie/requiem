<script>
  import {t,tr} from '../lib/i18n.js';
  // The window to choose the photo of a library artist (#95): the one of a page of YouTube Music, or an image.
  import {createEventDispatcher, onMount} from 'svelte';
  import {call} from '../lib/api.js';
  import {mobileImport} from '../lib/native.js';
  import {MAX_IMAGE, photoProblem} from '../lib/artistPhoto.js';

  export let id;
  export let name = '';
  export let chosen = false;
  const dispatch = createEventDispatcher();
  const path = `/api/artist-photos/${encodeURIComponent(id)}`;
  let dialog, picker, link = '', problem = '', busy = false;
  onMount(() => dialog.showModal());

  async function change(work) {
    busy = true; problem = '';
    try {
      if (await work() === false) return;
      dispatch('changed');
      dialog.close();
    } catch (e) { problem = photoProblem(e); }
    finally { busy = false; }
  }
  const useLink = () => change(() => call(path, {method: 'PUT', body: JSON.stringify({link: link.trim()})}));
  const remove = () => change(() => call(path, {method: 'DELETE'}));
  function pick() {
    // The phone opens its own picker and sends the file.
    if (mobileImport) change(async () => !(await mobileImport.pickCover({kind: 'artist', id})).cancelled);
    else { picker.value = ''; picker.click(); }
  }
  function upload() {
    const file = picker.files?.[0];
    if (!file) return;
    if (file.size > MAX_IMAGE) { problem = tr('playlists.coverTooBig'); return; }
    change(() => call(path, {method: 'PUT', body: file, headers: {'Content-Type': file.type || 'application/octet-stream'}}));
  }
</script>

<dialog bind:this={dialog} on:close={() => dispatch('close')} aria-labelledby="artist-photo-title"
  class="bg-requiem-surface text-requiem-text border border-white/10 rounded-2xl p-6 w-[90vw] max-w-md shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-xs">
  <h3 id="artist-photo-title" class="text-lg font-semibold mb-4">{$t('artistphoto.title', {name})}</h3>
  <form on:submit|preventDefault={useLink}>
    <label for="artist-photo-link" class="block text-sm mb-1">{$t('artistphoto.link')}</label>
    <input id="artist-photo-link" type="text" inputmode="url" autocomplete="off" bind:value={link} disabled={busy} aria-describedby="artist-photo-help"
      placeholder="https://music.youtube.com/channel/…"
      class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 border border-white/10">
    <p id="artist-photo-help" class="text-xs text-requiem-muted mt-1 mb-3">{$t('artistphoto.help')}</p>
    <button type="submit" disabled={busy || !link.trim()} class="wide accent">{$t('artistphoto.useLink')}</button>
  </form>
  <button type="button" disabled={busy} class="wide" on:click={pick}>{$t('artistphoto.image')}</button>
  {#if chosen}<button type="button" disabled={busy} class="wide" on:click={remove}>{$t('artistphoto.remove')}</button>{/if}
  {#if problem}<p role="alert" class="text-sm text-red-400 mt-3">{problem}</p>
  {:else if busy}<p role="status" class="text-sm text-requiem-muted mt-3">{$t('artistphoto.saving')}</p>{/if}
  <div class="flex justify-end mt-4">
    <button type="button" class="px-5 py-2.5 bg-white/5 hover:bg-white/10 rounded-xl text-sm font-medium transition-colors" on:click={() => dialog.close()}>{$t('common.cancel')}</button>
  </div>
  <input hidden type="file" accept="image/jpeg,image/png,image/webp" bind:this={picker} on:change={upload}>
</dialog>

<style>
  .wide{display:block;width:100%;min-height:44px;margin-top:8px;border-radius:12px;background:#ffffff0d;font-size:.9rem;font-weight:500}
  .wide:hover:enabled{background:#ffffff1a}
  .wide:disabled{opacity:.5}
  .accent:enabled{background:var(--color-requiem-accent);color:var(--color-requiem-bg);font-weight:600}
  .accent:hover:enabled{background:var(--color-requiem-accentHover)}
</style>

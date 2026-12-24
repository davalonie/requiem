<script>
  import {t} from '../lib/i18n.js';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import TrackList from './TrackList.svelte';
  import PhoneToolbar from './PhoneToolbar.svelte';
  import ShuffleToggle from './ShuffleToggle.svelte';
  import PhonePlayButton from './PhonePlayButton.svelte';

  // The page of an album on the phone, of the library or of YouTube Music: the cover once, in the head,
  // and rows with their number. Its download button goes in the slot: each origin saves in its own place.
  export let title = '', artist = '', cover = '', songs = [], duration = 0, loading = false, error = '';
  export let load = () => {};
  let list;
  $: minutes = Math.round((duration || songs.reduce((n, s) => n + (s.duration || 0), 0)) / 60);
</script>

<section use:pullRefresh={load} class="phone-album phone-tracks">
  <PhoneToolbar {title} on:back />
  {#if error}<p role="alert">{error} <button on:click={load}>{$t('common.retry')}</button></p>
  {:else if loading}<p role="status">{$t('phonealbum.loading')}</p>
  {:else}
    <div class="album-info">
      <div class="sleeve">{#if cover}<img src={cover} alt="" referrerpolicy="no-referrer" on:error={e => e.currentTarget.hidden = true}>{/if}</div>
      <h2>{title}</h2><p>{artist}</p>
      <small>{$t('common.songs', {count: songs.length})} · {$t('phonelist.minutes', {count: minutes})}</small>
    </div>
    <div class="album-actions">
      <slot />
      <ShuffleToggle /><PhonePlayButton disabled={!songs.length} label={$t('phonealbum.play')} on:click={() => list.playFromHeader()} />
    </div>
    <TrackList bind:this={list} {songs} thumbs={false} tools={false} heart={false} onRefresh={load} />
  {/if}
</section>

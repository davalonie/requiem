<script>
  import {t} from '../lib/i18n.js';
  import MaterialIcon from './MaterialIcon.svelte';
  import {playList} from '../lib/stores/playerStore.js';
  import ShuffleToggle from './ShuffleToggle.svelte';
  import PhonePlayButton from './PhonePlayButton.svelte';
  export let filterQuery='',sortKey='added-desc',songs=[],placeholder,search=true;
</script>
{#if search}
  <label class="phone-song-filter"><MaterialIcon name="search" /><input type="search" bind:value={filterQuery} aria-label={placeholder} {placeholder}></label>
{/if}
<div class="song-actions">
  <label>{$t('songs.sortLabel')} <select bind:value={sortKey} aria-label={$t('songs.sort')}>
    {#each [['added-desc','songs.recent'],['artist-asc','songs.artistAZ'],['artist-desc','songs.artistZA'],['title-asc','songs.az'],['title-desc','songs.za'],['duration-asc','songs.shortest'],['duration-desc','songs.longest']] as [id,label]}<option value={id}>{$t(label)}</option>{/each}
  </select></label>
  <ShuffleToggle/><PhonePlayButton disabled={!songs.length} label={$t('offline.playAll')} on:click={()=>playList(songs)} />
</div>

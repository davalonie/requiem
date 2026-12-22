<script>
  import {t} from '../lib/i18n.js';
  import {createEventDispatcher} from 'svelte';
  /** The albums of an artist: `[{key, name, cover, note, album}]`. `open` gives the album pressed. */
  export let title = '', albums = [];
  const dispatch = createEventDispatcher();
</script>

{#if albums.length}
  <h2>{title}</h2>
  <ul class="albums">
    {#each albums as a (a.key)}
      <li><button class="album" aria-label={$t('home.open', {name: a.name})} on:click={() => dispatch('open', a.album)}>
        <span class="cover">{#if a.cover}<img src={a.cover} alt="" loading="lazy" referrerpolicy="no-referrer" on:error={e => e.currentTarget.hidden = true}>{/if}</span>
        <b>{a.name}</b><small>{a.note}</small>
      </button></li>
    {/each}
  </ul>
{/if}

<style>
  h2{font-size:1.1rem;font-weight:700;margin:20px 0 8px}
  .albums{list-style:none;margin:0;padding:0;display:grid;grid-template-columns:repeat(auto-fill,minmax(140px,1fr));gap:16px}
  .album{width:100%;display:flex;flex-direction:column;gap:4px;text-align:left;min-width:0}
  .cover{display:block;width:100%;aspect-ratio:1;border-radius:8px;overflow:hidden;background:#2e2e2e}
  .cover img{width:100%;height:100%;object-fit:cover}
  .album b{font-weight:500;font-size:.95rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .album small{color:#b3b3b3;font-size:.8rem}
</style>

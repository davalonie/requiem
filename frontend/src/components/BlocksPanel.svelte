<script>
  // «No recomendar» in Ajustes (#87): what this account asked not to have suggested, to take it back.
  import {onMount} from 'svelte';
  import {t} from '../lib/i18n.js';
  import {blocks, loadBlocks, setBlocked} from '../lib/recommend.js';
  let error = '', busy = false;
  async function load() { error = ''; try { await loadBlocks(); } catch (e) { error = e.message; } }
  async function resume(what) {
    if (busy) return;
    busy = true; error = '';
    try { await setBlocked(what, false); } catch (e) { error = e.message; } finally { busy = false; }
  }
  onMount(load);
  $: rows = [
    ...($blocks?.artists || []).map(name => ({key: `a:${name}`, title: name, note: $t('search.artist'), what: {artist: name}})),
    ...($blocks?.tracks || []).map(track => ({key: `t:${track.source}:${track.source_id}`, title: track.title, note: track.artist, what: {track}})),
  ];
</script>

<h2>{$t('recommend.title')}</h2>
<div class="card">
  <p class="muted">{$t(rows.length ? 'recommend.hint' : 'recommend.empty')}</p>
  {#if error}<p class="error" role="alert">{error} <button on:click={load}>{$t('common.retry')}</button></p>{/if}
  {#if rows.length}
    <ul>
      {#each rows as row (row.key)}
        <li><span><b>{row.title}</b><small>{row.note}</small></span>
          <button class="again" disabled={busy} aria-label={$t('recommend.resumeOf', {name: row.title})} on:click={() => resume(row.what)}>{$t('recommend.resume')}</button></li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  h2{margin:1.5rem 0 .5rem .25rem;font-size:.78rem;letter-spacing:.08em;text-transform:uppercase;font-weight:700;color:var(--color-requiem-muted)}
  .card{background:#ffffff0a;border-radius:14px;padding:1rem;display:grid;gap:.85rem}
  .muted,small{color:var(--color-requiem-muted);font-size:.85rem;line-height:1.35}
  .error{color:#ffb4a8;font-size:.85rem}.error button{text-decoration:underline}
  ul{display:grid;gap:.25rem;max-height:22rem;overflow-y:auto}
  li{display:flex;align-items:center;gap:.75rem;min-height:48px}
  li span{flex:1;min-width:0;display:flex;flex-direction:column}
  b,small{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  b{font-weight:600;color:#fff}
  .again{flex:none;min-height:40px;padding:0 .9rem;border-radius:99px;border:1px solid #ffffff33;font-size:.85rem;font-weight:600}
  .again:disabled{opacity:.5}
</style>

<script>
  // «Copias de audio en el servidor» (#84): what the server keeps to avoid asking a provider twice.
  // Only for administrators; a server without this route (0.X) shows nothing.
  import {sure} from '../lib/ask.js';
  import {onMount} from 'svelte';
  import {call} from '../lib/api.js';
  import {t, tr} from '../lib/i18n.js';

  export let fmtBytes;
  const path = '/api/admin/audio-cache';
  let status = null, busy = false, message = '', failed = false;

  async function load() {
    try { status = await call(path); } catch { status = null; }
  }
  async function clear() {
    if (busy || !await sure(tr('audioCache.confirm'), tr('audioCache.clear'))) return;
    busy = true; message = ''; failed = false;
    try {
      const done = await call(path, {method: 'DELETE'});
      message = tr('audioCache.cleared', {size: fmtBytes(done.freedBytes)});
    } catch (e) { message = e.message; failed = true; }
    await load();
    busy = false;
  }
  $: rows = status ? [
    ['audioCache.disk', status.disk],
    ['audioCache.memory', status.memory],
    ['audioCache.saving', status.saving],
  ].filter(([, side]) => side.limitBytes > 0) : [];
  onMount(load);
</script>

{#if status}
  <h2>{$t('audioCache.title')}</h2>
  <div class="card">
    <p class="muted">{$t('audioCache.hint')}</p>
    {#each rows as [name, side] (name)}
      <p class="row"><span>{$t(name)}</span><b>{$t('audioCache.used', {used: fmtBytes(side.usedBytes), limit: fmtBytes(side.limitBytes)})}</b></p>
    {/each}
    <button class="chip" disabled={busy} on:click={clear}>{#if busy}<i aria-hidden="true" class="ph ph-circle-notch spin"></i>{/if} {$t('audioCache.clear')}</button>
    {#if message}<p class:ok={!failed} class:error={failed} role={failed ? 'alert' : 'status'}>{message}</p>{/if}
  </div>
{/if}

<style>
  h2{margin:1.5rem 0 .5rem .25rem;font-size:.78rem;letter-spacing:.08em;text-transform:uppercase;font-weight:700;color:var(--color-requiem-muted)}
  .card{background:#ffffff0a;border-radius:14px;padding:1rem;display:grid;gap:.7rem}
  .muted{color:var(--color-requiem-muted);font-size:.85rem;line-height:1.35}
  .row{display:flex;flex-wrap:wrap;justify-content:space-between;gap:.2rem 1rem;font-size:.9rem}
  .row b{font-weight:600;color:#fff}
  .chip{justify-self:start;padding:.45rem .85rem;border-radius:99px;background:#ffffff12;font-size:.85rem;font-weight:600;color:#fff}
  .chip:disabled{opacity:.5}
  .error{color:#ffb4a8;font-size:.85rem}
  .ok{color:#9be7c4;font-size:.85rem}
  .spin{animation:spin 1s linear infinite}
  @keyframes spin{to{transform:rotate(360deg)}}
</style>

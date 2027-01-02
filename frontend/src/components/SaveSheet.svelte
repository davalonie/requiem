<script>
  import {t} from '../lib/i18n.js';
  // «Guardar en una playlist»: search, «Nueva playlist», Tus favoritos and your playlists with a round ✓ where the song
  // is. Each tick is saved by itself, and the sheet can be closed meanwhile (lib/saveQueue.js). A bottom sheet on a
  // phone, a dialog wider.
  import {saveSheet, sheet, queue, openSheet, closeSheet, toggleIn, createWith, FAVORITES} from '../lib/saveSong.js';
  import {coverArtUrl, artSize} from '../lib/api.js';
  import {trackArtUrl} from '../lib/stores/playerStore.js';
  import Cover from './Cover.svelte';
  let track = null, query = '', byCount = false, creating = false, name = '', fresh = [];

  $: if ($saveSheet !== track) open($saveSheet);
  function open(next) {
    track = next; query = ''; creating = false; name = ''; fresh = [];
    if (next) void openSheet(next); else sheet.set(null);
  }
  const fold = s => (s || '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();
  $: s = $sheet;
  $: waiting = $queue.songs[s?.key] || {};
  // A playlist made a moment ago goes first, under its own id as soon as the server gives it one.
  $: mine = fresh.map(id => $queue.ids[id] || id);
  $: lists = [...(s?.playlists || []), ...Object.entries($queue.made)
    .filter(([id]) => !s?.playlists.some(p => p.id === id)).map(([id, p]) => ({id, name: p.name, songCount: 0}))];
  $: shown = lists.filter(p => !query.trim() || fold(p.name).includes(fold(query.trim())))
    .sort((a, b) => mine.indexOf(b.id) - mine.indexOf(a.id)
      || (byCount ? (b.songCount || 0) - (a.songCount || 0) : 0) || a.name.localeCompare(b.name, 'es'));
  const ticked = (id, waiting, s) => waiting[id] && waiting[id].phase !== 'failed' ? waiting[id].on : !!s?.included.has(id);
  // What goes under the name while it is not saved yet: its text, and whether it turns, waits or went wrong.
  const NOTES = {
    slow: on => ['busy', on ? 'save.saving' : 'save.removing'],
    offline: on => ['away', on ? 'save.willSave' : 'save.willRemove'],
    later: () => ['away', 'save.later'],
  };
  const note = (id, waiting) => {
    const w = waiting[id];
    return !w ? null : w.phase === 'failed' ? ['bad', w.reason] : NOTES[w.phase]?.(w.on) || null;
  };
  const songs = (p, waiting) => Math.max(0, (p.songCount || 0) + (waiting[p.id] && waiting[p.id].phase !== 'failed' && s && waiting[p.id].on !== s.included.has(p.id) ? (waiting[p.id].on ? 1 : -1) : 0));
  $: rows = [{id: FAVORITES, name: $t('lists.liked'), liked: true}, ...shown].map(p =>
    ({...p, on: ticked(p.id, waiting, s), note: note(p.id, waiting), count: songs(p, waiting), retry: waiting[p.id]?.phase === 'failed' && waiting[p.id].retry}));

  function create() {
    const text = name.trim(); if (!text) return;
    fresh = [...fresh, createWith(text)];
    name = ''; creating = false; query = '';
  }
  const focus = node => node.focus();
</script>

<svelte:window on:keydown={e => { if (track && e.key === 'Escape') closeSheet(); }} />

{#if track && s}
  <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
  <div class="scrim" on:click={closeSheet}></div>
  <section class="sheet" role="dialog" aria-modal="true" aria-labelledby="save-title save-song">
    <span class="grip" aria-hidden="true"></span>
    <header>
      <span class="cover"><Cover covers={[trackArtUrl(track, artSize(64, 160))]} size={160} /></span>
      <div class="who">
        <p class="over" id="save-title">{$t('save.title')}</p>
        <h2 id="save-song">{track.title}</h2>
        {#if track.artist}<p class="artist">{track.artist}</p>{/if}
      </div>
      <button class="x" aria-label={$t('common.close')} on:click={closeSheet}><i aria-hidden="true" class="ph ph-x"></i></button>
    </header>
    <label class="finder"><i aria-hidden="true" class="ph ph-magnifying-glass"></i>
      <input type="search" bind:value={query} placeholder={$t('save.search')} aria-label={$t('save.search')}></label>
    {#if s.problem}<p class="message" role="status">{$t(s.problem)}</p>{/if}

    {#if s.key}<ul>
      <li>{#if creating}
        <form class="make" on:submit|preventDefault={create}>
          <input use:focus bind:value={name} maxlength="150" placeholder={$t('save.newName')} aria-label={$t('save.newName')}
            on:keydown={e => { if (e.key === 'Escape') { e.stopPropagation(); creating = false; } }}>
          <button disabled={!name.trim()}>{$t('playlists.create')}</button>
        </form>
      {:else}
        <button class="row" on:click={() => creating = true}><span class="art plus"><i aria-hidden="true" class="ph ph-plus"></i></span>
          <span class="t"><b>{$t('playlists.new')}</b></span></button>
      {/if}</li>
      {#each rows as p (p.id)}
        <li class="item">
          <button class="row" role="checkbox" aria-checked={p.on} aria-label={p.name} on:click={() => toggleIn(p.id, p.name, !p.on)}>
            <span class="art">{#if p.liked}<Cover variant="liked" />{:else}<Cover covers={p.coverArt ? [coverArtUrl(p.coverArt, artSize(48, 96, 300))] : (p.covers || [])} size={96} />{/if}</span>
            <span class="t"><b>{p.name}</b>
              {#if p.note}<small class={p.note[0]} role="status">{#if p.note[0] === 'away'}<i aria-hidden="true" class="ph ph-cloud-slash"></i>{/if}{$t(p.note[1])}</small>
              {:else if !p.liked}<small>{$t('common.songs', {count: p.count})}{p.members?.length ? ' · ' + $t('share.with', {names: p.members.join(', ')}) : ''}</small>{/if}</span>
            {#if p.retry}<span class="space" aria-hidden="true"></span>{/if}
            <span class="tick" class:on={p.on} class:busy={p.note?.[0] === 'busy'} class:unknown={!s.known && !waiting[p.id]} aria-hidden="true"><i class="ph-bold ph-check"></i></span>
          </button>
          {#if p.retry}<button class="again" on:click={() => queue.retry(s.key, p.id)}>{$t('common.retry')}</button>{/if}
        </li>
        {#if p.liked}<li class="head"><span>{$t('save.yours')}</span>
          {#if lists.length > 1}<button aria-label="{$t('save.order')}: {$t(byCount ? 'save.byCount' : 'save.byName')}" on:click={() => byCount = !byCount}>{$t(byCount ? 'save.byCount' : 'save.byName')} <i aria-hidden="true" class="ph ph-arrows-down-up"></i></button>{/if}</li>{/if}
      {/each}
      {#if !shown.length && (lists.length || !s.loading)}
        <li class="none">{lists.length ? $t('save.noMatch', {query: query.trim()}) : s.problem ? '' : $t('save.none')}</li>
      {/if}
    </ul>{/if}
  </section>
{/if}

<style>
  .scrim{position:fixed;inset:0;background:#000000a8;z-index:190}
  .sheet{position:fixed;z-index:200;left:0;right:0;bottom:0;max-height:88vh;display:flex;flex-direction:column;color:#fff;
    background:#1f1b26;border-radius:28px 28px 0 0;padding:10px 0 calc(12px + env(safe-area-inset-bottom,0px));box-shadow:0 -12px 40px #0009}
  /* On the phone the sheet stays above the keyboard (--ime), as ModalBottomSheet does. */
  :global(.android) .sheet{bottom:var(--ime,0px);max-height:calc(88vh - var(--ime,0px))}
  .grip{align-self:center;width:36px;height:4px;border-radius:2px;background:#ffffff40;margin-bottom:14px;flex:none}
  header{display:flex;gap:14px;align-items:center;padding:0 20px 16px;flex:none}
  .cover{width:64px;height:64px;flex:none;border-radius:10px;overflow:hidden;box-shadow:0 6px 18px #0006}
  .who{flex:1;min-width:0}
  .over{font-size:12px;line-height:16px;color:var(--color-requiem-accent);font-weight:600;margin-bottom:2px}
  /* The whole title is read; one without an end still leaves room for the playlists. */
  h2{font-size:17px;line-height:22px;font-weight:700;overflow-wrap:anywhere;max-height:132px;overflow-y:auto}
  .artist{font-size:14px;line-height:20px;color:var(--color-requiem-muted);margin-top:2px;overflow-wrap:anywhere}
  /* The phone closes with back or outside, as every sheet of the app; the button stays for a screen reader. */
  .x{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}
  .x:focus-visible{position:static;width:40px;height:40px;clip-path:none}
  .finder{display:flex;align-items:center;gap:12px;height:48px;margin:0 20px 8px;padding:0 16px;border-radius:24px;background:#ffffff12;color:var(--color-requiem-muted);flex:none}
  .finder:focus-within{box-shadow:inset 0 0 0 2px var(--color-requiem-accent)}
  .finder i{font-size:20px;line-height:1;display:grid;place-items:center}
  .finder input{flex:1;min-width:0;height:48px;line-height:24px;padding:0;margin:0;font-size:16px;color:#fff;background:transparent;border:0;outline:0;appearance:none}
  .finder input::placeholder{color:var(--color-requiem-muted);opacity:1}
  .message{margin:0 20px 8px;font-size:13px;line-height:18px;color:#ddc7ff}
  ul{list-style:none;margin:0;padding:0 8px;overflow-y:auto;min-height:0;overscroll-behavior:contain}
  .item{position:relative}
  .row{width:100%;display:flex;align-items:center;gap:14px;min-height:64px;padding:6px 12px;border-radius:14px;text-align:left}
  @media(hover:hover){.row:hover{background:#ffffff0a}}
  .row:focus-visible,.again:focus-visible,.head button:focus-visible{outline:2px solid var(--color-requiem-accent);outline-offset:-2px}
  .art{width:48px;height:48px;flex:none;border-radius:8px;overflow:hidden;display:block}
  .plus{display:grid;place-items:center;font-size:22px;background:#c4a3ff24;color:var(--color-requiem-accent)}
  .t{flex:1;min-width:0}
  .t b{display:block;font-size:16px;line-height:22px;font-weight:500;overflow-wrap:anywhere}
  .t small{display:flex;align-items:center;gap:5px;font-size:13px;line-height:18px;color:var(--color-requiem-muted)}
  .t small.busy,.t small.away{color:#ddc7ff}
  .t small.bad{color:#f2b8b5}
  .tick{position:relative;width:28px;height:28px;flex:none;border-radius:50%;box-shadow:inset 0 0 0 2px #ffffff59;display:grid;place-items:center;
    color:transparent;font-size:15px;transition:background-color .12s,transform .12s}
  .tick.on{background:var(--color-requiem-accent);box-shadow:none;color:#1c1326}
  .tick.unknown{opacity:.45}
  .row:active .tick{transform:scale(.88)}
  .tick.busy::after{content:'';position:absolute;inset:-5px;border-radius:50%;border:2px solid var(--color-requiem-accent);border-right-color:transparent;animation:turn .9s linear infinite}
  @keyframes turn{to{transform:rotate(1turn)}}
  @media(prefers-reduced-motion:reduce){.tick.busy::after{animation-duration:4s}.tick{transition:none}}
  .space{width:96px;flex:none}
  .again{position:absolute;right:54px;top:50%;transform:translateY(-50%);width:96px;min-height:40px;border-radius:20px;color:var(--color-requiem-accent);background:#c4a3ff1f;font-weight:600;font-size:14px}
  .head{display:flex;align-items:center;justify-content:space-between;min-height:40px;padding:0 4px 0 12px;font-size:13px;color:var(--color-requiem-muted);font-weight:600}
  .head button{display:flex;gap:5px;align-items:center;min-height:40px;padding:0 8px;border-radius:20px;color:var(--color-requiem-accent);font-weight:600}
  .make{display:flex;gap:10px;align-items:center;min-height:64px;padding:8px 12px}
  .make input{flex:1;min-width:0;height:48px;line-height:24px;padding:0 16px;border:0;outline:0;border-radius:12px;background:#ffffff12;box-shadow:inset 0 0 0 2px var(--color-requiem-accent);font-size:16px;color:#fff}
  .make button{height:48px;padding:0 20px;border-radius:24px;background:var(--color-requiem-accent);color:#16121d;font-weight:700;font-size:15px;flex:none}
  .make button:disabled{opacity:.45}
  .none{color:var(--color-requiem-muted);padding:12px;font-size:14px}
  @media(min-width:768px){
    .sheet{left:50%;right:auto;bottom:auto;top:50%;transform:translate(-50%,-50%);width:480px;max-height:min(680px,88vh);border-radius:28px;padding:22px 0 14px}
    .grip{display:none}
    header{padding-right:14px}
    .x{position:static;width:40px;height:40px;clip-path:none;border-radius:50%;display:grid;place-items:center;color:#ccc;font-size:20px;align-self:flex-start;flex:none}
    .x:hover{background:#ffffff14;color:#fff}
  }
</style>

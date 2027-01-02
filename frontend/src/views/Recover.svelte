<script>
  // What a server restored without its music leaves to do (#101): see what is missing, choose, and follow it.
  import {onMount} from 'svelte';
  import {t, tr} from '../lib/i18n.js';
  import {search} from '../lib/api.js';
  import {externalSong} from '../lib/externalSongs.js';
  import {playQueue} from '../lib/stores/playerStore.js';
  import {currentView, showView} from '../lib/stores/viewStore.js';
  import {loadRecovery, loadLost, startRecovery, pauseRecovery, resumeRecovery, useOther, giveUp, wanted, cost, timeText, sizeText, clockText} from '../lib/recover.js';

  const EVERY = 3000, STEP = 100;
  let state = null, lost = null, chosen = new Set(), sure = false, error = '', busy = false, shown = STEP;
  let other = null;
  let timer, alive = true, epoch = 0;

  /** One question at a time; an answer that comes late changes nothing. */
  async function ask(what) {
    const mine = ++epoch;
    clearTimeout(timer);
    const answer = await what();
    if (!alive || mine !== epoch) return;
    take(answer);
  }
  function take(answer) {
    const before = state;
    state = answer; error = '';
    if (state.state === 'running') {
      lost = null;
      timer = setTimeout(() => { if ($currentView === 'recover') void refresh(); }, EVERY);
    } else if (state.state === 'idle' && state.allowed && state.missing && !lost) void list();
    else if (before?.state === 'running' && !state.missing) lost = null;
  }
  async function refresh() {
    try { await ask(loadRecovery); }
    catch (e) { if (alive) { error = e.message; if (state?.state === 'running') timer = setTimeout(refresh, EVERY * 3); } }
  }
  async function list() {
    try {
      const found = await loadLost();
      if (!alive) return;
      lost = found; chosen = wanted(found.songs); sure = false; shown = STEP;
    } catch (e) { if (alive) error = e.message; }
  }
  async function act(what) {
    if (busy) return;
    busy = true; error = '';
    try { await ask(what); } catch (e) { if (alive) error = e.status === 409 && other ? tr('recover.taken') : e.message; }
    busy = false;
  }
  onMount(() => {
    const stop = currentView.subscribe(view => { clearTimeout(timer); if (view === 'recover') { lost = null; void refresh(); } });
    return () => { alive = false; clearTimeout(timer); stop(); };
  });

  const toggle = id => { chosen.has(id) ? chosen.delete(id) : chosen.add(id); chosen = chosen; };
  function all(songs, on) { for (const s of songs) on ? chosen.add(s.id) : chosen.delete(s.id); chosen = chosen; }
  $: confirmed = !lost?.empty || sure;
  $: groups = lost ? [{songs: lost.songs.filter(s => !s.earlier)}, {earlier: true, songs: lost.songs.filter(s => s.earlier)}].filter(g => g.songs.length) : [];
  $: sum = lost && state ? cost(lost.songs, chosen, state.each) : null;
  $: total = state ? state.done + state.waiting + state.failed.length : 0;
  const start = () => act(() => startRecovery(lost.songs.filter(s => !chosen.has(s.id)).map(s => s.id), sure));

  async function look(song) {
    if (other?.id === song.id) { other = null; return; }
    other = {id: song.id, rows: null, error: ''};
    try {
      const found = await search(`${song.artist} ${song.title}`, 6);
      if (other?.id === song.id) other = {...other, rows: found.songs.filter(r => r.videoId !== song.id)};
    } catch (e) { if (other?.id === song.id) other = {...other, rows: [], error: e.message}; }
  }
  async function use(song, row) { await act(() => useOther(song.id, row.videoId)); if (!error) other = null; }
  const length = s => s ? `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, '0')}` : '';
</script>

<section class="recover music-page">
  <button class="back" data-phone-back on:click={() => showView('more')}>← {$t('nav.more')}</button>
  <h1>{$t('recover.title')}</h1>
  {#if error}<p class="error" role="alert">{error} <button on:click={() => lost || !state ? refresh() : (refresh(), list())}>{$t('common.retry')}</button></p>{/if}

  {#if !state}{#if !error}<p role="status">{$t('recover.looking')}</p>{/if}
  {:else if !state.allowed}<p>{$t('recover.notAllowed')}</p>
  {:else}
    {#if state.state !== 'idle'}
      <div class="panel" aria-live="polite">
        <b>{$t(state.state === 'running' ? 'recover.going' : 'recover.paused', {count: state.waiting})}</b>
        <div class="bar" role="progressbar" aria-label={$t('recover.title')} aria-valuemin="0" aria-valuemax={total} aria-valuenow={total - state.waiting}><div style:width="{total ? (total - state.waiting) / total * 100 : 0}%"></div></div>
        <p>{$t('recover.progress', {done: total - state.waiting, total})}{#if state.state === 'running' && !state.wait}{' · '}{$t('recover.time', {time: timeText(Math.ceil(state.waiting * state.each / 60))})}{/if}</p>
        {#if state.wait}<p class="note">{$t(`recover.wait.${state.wait.reason}`, {time: clockText(state.wait.until)})}</p>
        {:else if state.song}<p>{$t('recover.now', state.song)}</p>{/if}
        {#if state.stopped}<p class="note">{$t(`recover.stopped.${state.stopped}`)}</p>{/if}
        {#if state.state === 'running'}<p>{$t('recover.slow')}</p>{/if}
        <button class:go={state.state !== 'running'} disabled={busy} on:click={() => act(state.state === 'running' ? pauseRecovery : resumeRecovery)}>{$t(state.state === 'running' ? 'recover.pause' : 'recover.resume')}</button>
      </div>
    {:else if state.done}<p class="note" role="status">{$t('recover.done', {count: state.done})}</p>{/if}

    {#if state.failed.length}
      <h2>{$t('recover.failed', {count: state.failed.length})}</h2>
      {#if state.state === 'idle' && state.failed.some(s => !s.gone)}<button disabled={busy} on:click={() => act(resumeRecovery)}>{$t('recover.again')}</button>{/if}
      <ul>{#each state.failed as song (song.id)}
        <li class="lostsong"><div class="row"><span><b>{song.title}</b><small>{song.artist} · {$t(song.gone ? 'recover.gone' : 'recover.error')}</small></span></div>
          <div class="actions"><button aria-expanded={other?.id === song.id} on:click={() => look(song)}>{$t('recover.other')}</button>
            <button disabled={busy} on:click={() => act(() => giveUp(song.id))}>{$t('recover.giveUp')}</button></div>
          {#if other?.id === song.id}
            <div class="other">
              {#if !other.rows}<p role="status">{$t('recover.looking')}</p>
              {:else if other.error}<p class="error" role="alert">{other.error}</p>
              {:else if !other.rows.length}<p>{$t('recover.otherNone')}</p>
              {:else}<p>{$t('recover.otherWhy')}</p>
                {#each other.rows as row (row.videoId)}<div class="row">
                  <button class="play" aria-label={$t('recover.listen', {title: row.title})} on:click={() => playQueue([externalSong(row)])}><i aria-hidden="true" class="ph-fill ph-play"></i></button>
                  <span><b>{row.title}</b><small>{[row.channel, row.album, length(row.duration)].filter(Boolean).join(' · ')}</small></span>
                  <button disabled={busy} on:click={() => use(song, row)}>{$t('recover.use')}</button></div>{/each}{/if}
            </div>
          {/if}</li>
      {/each}</ul>
    {/if}

    {#if state.state === 'idle'}
      {#if !state.missing}{#if !state.done && !state.failed.length}<p>{$t('recover.nothing')}</p>{/if}
      {:else if !lost}{#if !error}<p role="status">{$t('recover.looking')}</p>{/if}
      {:else}
        <p>{$t('recover.intro')}</p><p>{$t('recover.slow')}</p>
        {#if lost.empty}<div class="panel warn"><b>{$t('recover.empty')}</b><p>{$t('recover.emptyWhy')}</p>
          <label><input type="checkbox" bind:checked={sure}> {$t('recover.emptySure')}</label></div>{/if}
        <div class="start">
          <button class="go" disabled={busy || !sum.count || !confirmed} on:click={start}>{$t('recover.start', {count: sum.count})}</button>
          {#if sum.count}<small>{$t('recover.about', {songs: $t('common.songs', {count: sum.count}), size: sizeText(sum.bytes), time: timeText(sum.minutes)})}</small>{/if}
        </div>
        {#each groups as group}
          <div class="heading"><h2>{#if group.earlier}{$t('recover.earlier')}{:else}{$t('recover.missing', {count: group.songs.length})}{/if}</h2>
            <span><button on:click={() => all(group.songs, true)}>{$t('recover.all')}</button><button on:click={() => all(group.songs, false)}>{$t('recover.none')}</button></span></div>
          {#if group.earlier}<p>{$t('recover.earlierWhy')}</p>{/if}
          <ul>{#each group.songs.slice(0, shown) as song (song.id)}
            <li><label class="row"><input type="checkbox" checked={chosen.has(song.id)} on:change={() => toggle(song.id)}>
              <span><b>{song.title}</b><small>{[song.artist, song.album].filter(Boolean).join(' · ')}{#if song.left}{' · '}{$t('recover.left')}{/if}</small></span></label></li>
          {/each}</ul>
          {#if group.songs.length > shown}<button on:click={() => shown += STEP * 5}>{$t('recover.more')}</button>{/if}
        {/each}
        {#if lost.without.length}<details><summary>{$t('recover.without', {count: lost.without.length})}</summary><p>{$t('recover.withoutWhy')}</p>
          <ul>{#each lost.without.slice(0, 500) as song}<li class="row"><span><b>{song.title}</b><small>{song.artist}</small></span></li>{/each}</ul></details>{/if}
      {/if}
    {/if}
  {/if}
</section>

<style>
  .recover{max-width:760px;margin:0 auto;padding:20px 16px 48px;line-height:1.45}
  .recover .back{margin-bottom:14px;color:var(--color-requiem-muted);background:none;border:0;padding:0;min-height:40px;font-weight:400}
  h1{font-size:1.8rem;font-weight:750;margin-bottom:10px}
  h2{font-size:1.1rem;font-weight:650}
  p{margin:8px 0;color:var(--color-requiem-muted);max-width:70ch;overflow-wrap:anywhere}
  .note{color:#fff}
  .error{color:#fca5a5}
  button{min-height:40px;padding:0 16px;border-radius:20px;font-weight:600;background:#ffffff14}
  button:disabled{opacity:.45}
  .go{background:var(--color-requiem-accent);color:#16121d}
  .panel{margin:14px 0;padding:18px;border-radius:16px;background:#ffffff0d}
  .panel.warn{background:#3a2f1d}
  .recover .panel label{display:flex;flex-direction:row;align-items:center;justify-content:flex-start;gap:10px;min-height:44px;cursor:pointer}
  .bar{height:6px;margin:12px 0;border-radius:3px;background:#ffffff1f;overflow:hidden}
  .bar div{height:100%;background:var(--color-requiem-accent);transition:width .4s}
  .start{display:flex;flex-wrap:wrap;align-items:center;gap:8px 16px;margin:18px 0}
  .heading{display:flex;flex-wrap:wrap;justify-content:space-between;align-items:center;gap:8px;margin-top:24px}
  .heading span{display:flex;gap:8px}
  ul{margin:8px 0;padding:0;list-style:none}
  li+li{border-top:1px solid #ffffff0f}
  .row{display:flex;align-items:center;gap:14px;min-height:56px;padding:6px 0}
  .recover label.row{flex-direction:row;cursor:pointer}
  .row>span{flex:1;min-width:0;display:flex;flex-direction:column}
  .row b{font-weight:550;color:#fff;overflow-wrap:anywhere}
  small{color:var(--color-requiem-muted);font-size:.84rem;overflow-wrap:anywhere}
  input[type=checkbox]{width:20px;height:20px;flex:none;accent-color:var(--color-requiem-accent)}
  .lostsong{padding:8px 0 14px}
  .actions{display:flex;flex-wrap:wrap;gap:8px}
  .other{margin-top:12px;padding:6px 14px;border-radius:14px;background:#ffffff0a}
  .play{width:40px;padding:0;flex:none;display:grid;place-items:center}
  details{margin-top:24px}
  summary{cursor:pointer;min-height:40px;font-weight:600}
</style>

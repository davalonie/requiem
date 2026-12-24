<script>
  import {t,tr} from '../lib/i18n.js';
  // «Historial y estadisticas», as in the app (ListeningScreen): period, the summary card with its chart, your
  // number-one artist with their portrait, the ranking by artists, songs or albums, and what you heard lately.
  import {mobile} from '../lib/native.js';
  import {search, library, call, coverArtUrl} from '../lib/api.js';
  import {artUrl, toQueueTrack} from '../lib/homelab.js';
  import {currentView, openSearch,openLibraryArtist,openExternalArtist} from '../lib/stores/viewStore.js';
  import {playQueue,listenProblem} from '../lib/stores/playerStore.js';
  import {rejectedListens} from '../lib/listenDelivery.js';
  import {listenTime, chartDate, whenHeard, summaryPath, followSummary} from '../lib/listening.js';
  import {artistColor, artistInitial, artistDirectory, findArtist, nameKey} from '../lib/artistPage.js';
  import {onMount} from 'svelte';

  const PERIODS = [['week', 'stats.week'], ['month', 'stats.month'], ['year', 'stats.year'], ['always', 'stats.always']];
  const KINDS = [['artists', 'search.artists'], ['songs', 'search.songs'], ['albums', 'search.albums']];
  let period = 'month', kind = 'artists', data = null, failed = false, version = 0;
  let directory = new Map(), broken = new Set(), unfollow = () => {};

  async function load() {
    const mine = ++version; data = null; failed = false; unfollow();
    try {
      const path = summaryPath(period), r = await call(path);
      if (mine !== version) return;
      data = r;
      // The server may still be finding out who else performs these songs, or their photos (#51).
      if (r.pending) unfollow = followSummary(() => call(path), fresh => { data = fresh; });
    } catch { if (mine === version) failed = true; }
  }
  async function loadSide() {
    try {
      // The list Biblioteca shows (#32): each artist's own id and portrait, the same picture as on their page.
      const r = await library('requiemArtists');
      directory = artistDirectory((r.artists?.index || []).flatMap(i => i.artist || []));
    } catch { /* Without it every artist shows its initial. */ }
  }
  let artistError='';
  let artistRequest=0;
  async function openArtist({name, channelId}) {
    if(!mobile)return openSearch(name);
    const request=++artistRequest;
    artistError='';
    const local=findArtist(directory,name);
    if(local)return openLibraryArtist(local.id,local.name);
    if(channelId)return openExternalArtist(channelId);
    try {
      const result=await search(name,10,'youtube_music',undefined,'artists');
      if(request!==artistRequest || $currentView!=='listening')return;
      const matches=(result.artists||[]).filter(a=>a.name.toLowerCase()===name.toLowerCase());
      if(matches.length===1){openExternalArtist(matches[0].channelId);return;}
    }catch { if(request!==artistRequest || $currentView!=='listening')return; }
    artistError=tr('stats.artistMissing',{name});
  }
  function choose(id) { if (id !== period) { period = id; void load(); } }
  onMount(() => {
    const leave = currentView.subscribe(view => {
      if (view === 'listening') { void load(); void loadSide(); } else { version++; unfollow(); }
    });
    return () => { leave(); version++; unfollow(); };
  });

  const play = track => playQueue([{...toQueueTrack(track, artUrl(track, 300)), _from: tr('more.listening')}]);
  $: ranking = data ? data[kind] || [] : [];
  $: lead = data?.artists?.[0];
  // An artist's portrait, never a song's cover: the library's, or else the one of the page their song credits.
  // Without one (a shared name, a picture that does not load) the initial. A failed picture stays an initial when
  // the period changes.
  $: portrait = ({name, coverArt}) => {
    const cover = findArtist(directory, name)?.coverArt || coverArt;
    return cover && !broken.has(nameKey(name)) ? coverArtUrl(cover, 300) : '';
  };
  const failed_picture = name => broken = new Set(broken).add(nameKey(name));
  $: peak = Math.max(1, ...(data?.series || []).map(p => p.seconds));
</script>

<section class="stats">
  <h1>{$t('more.listening')}</h1>
  {#if artistError}<p role="status">{artistError}</p>{/if}
  {#if mobile && $listenProblem}<p role="alert">{$listenProblem}</p>{/if}
  {#if rejectedListens()}<p class="note" role="status">{$t('stats.rejected',{n:rejectedListens()})}</p>{/if}

  <nav class="chips" aria-label={$t('stats.period')}>{#each PERIODS as [id, label]}
    <button class="chip" class:on={period === id} aria-pressed={period === id} on:click={() => choose(id)}>{$t(label)}</button>
  {/each}</nav>

  {#if failed}<button class="link" on:click={load}>{$t('stats.retry')}</button>
  {:else if !data}<div class="progress" role="progressbar" aria-label={$t('player.loading')}><span></span></div>
  {:else if !data.count}<p class="muted">{$t('stats.none')}</p>
  {:else}
    <div class="card">
      <p class="label">{$t('stats.time')}</p>
      <p class="big">{listenTime(data.seconds)}</p>
      <p class="figures"><span><b>{data.count}</b> {$t('stats.listens',{count:data.count})}</span>
        <span><b>{data.distinct}</b> {$t('stats.artists',{count:data.distinct})}</span></p>
      <div class="chart" aria-hidden="true">{#each data.series as point}<span style:height="{point.seconds / peak * 100}%"></span>{/each}</div>
      <p class="range">{chartDate(data.series[0]?.date, period)} — {chartDate(data.series[data.series.length - 1]?.date, period)}</p>
    </div>

    {#if lead}
      <button class="lead" on:click={() => openArtist(lead)}>
        {#if portrait(lead)}<img class="avatar" src={portrait(lead)} alt="" on:error={() => failed_picture(lead.name)}>
        {:else}<span class="avatar initial" style:background={artistColor(lead.name)} aria-hidden="true">{artistInitial(lead.name)}</span>{/if}
        <span class="col"><small>{$t('stats.topArtist')}</small><b>{lead.name}</b>
          <small>{listenTime(lead.seconds)} · {$t('stats.listenCount',{count:lead.count})}</small></span>
      </button>
    {/if}

    <h2>{$t('stats.ranking')}</h2>
    <nav class="chips" aria-label={$t('stats.ranking')}>{#each KINDS as [id, label]}
      <button class="chip" class:on={kind === id} aria-pressed={kind === id} on:click={() => kind = id}>{$t(label)}</button>
    {/each}</nav>

    <ol class="ranking">{#each ranking as row, i}
      <li><button class="rank" class:top={i < 5} disabled={kind === 'albums'}
        on:click={() => kind === 'songs' ? play(row.track) : openArtist(row)}>
        <span class="pos">{i + 1}</span>
        {#if kind === 'artists'}
          {#if portrait(row)}<img class="avatar" src={portrait(row)} alt="" loading="lazy" on:error={() => failed_picture(row.name)}>
          {:else}<span class="avatar initial" style:background={artistColor(row.name)} aria-hidden="true">{artistInitial(row.name)}</span>{/if}
        {:else}<span class="cover"><img src={artUrl(row.track, 128)} alt="" loading="lazy" on:error={e => e.currentTarget.style.visibility = 'hidden'}></span>{/if}
        <span class="col"><b>{row.name}</b><small>{listenTime(row.seconds)} · {$t('stats.listenCount',{count:row.count})}</small>
          <span class="meter"><span style:width="{ranking[0].seconds ? row.seconds / ranking[0].seconds * 100 : 0}%"></span></span></span>
      </button></li>
    {/each}</ol>

    <h2>{$t('home.recent')}</h2>
    <div class="recents">{#each data.recent as row}
      <button class="recent" on:click={() => play(row.track)}>
        <span class="cover"><img src={artUrl(row.track, 128)} alt="" loading="lazy" on:error={e => e.currentTarget.style.visibility = 'hidden'}></span>
        <span class="col"><b>{row.track.title}</b><small>{row.track.artist} · {whenHeard(row.at)}</small></span>
      </button>
    {/each}</div>
  {/if}
</section>

<style>
  .stats{max-width:760px;margin:0 auto;padding:1.25rem 1rem 8rem;display:flex;flex-direction:column;gap:10px}
  h1{font-size:1.9rem;font-weight:800;color:#fff}
  h2{font-size:1.25rem;font-weight:700;color:#fff;margin-top:10px}
  .chips{display:flex;gap:6px;flex-wrap:wrap}
  .chip{padding:7px 14px;border-radius:8px;border:1px solid #ffffff30;font-size:.9rem;font-weight:500}
  .chip.on{background:#4a3d63;border-color:transparent;color:#fff}
  .muted{color:var(--color-requiem-muted)}
  .note{color:var(--color-requiem-muted);font-size:.88rem}
  .link{color:var(--color-requiem-accent);font-weight:600;text-align:left;padding:4px 0}
  .progress{height:4px;border-radius:2px;background:#ffffff14;overflow:hidden}
  .progress span{display:block;height:100%;width:35%;background:var(--color-requiem-accent);animation:slide 1.1s ease-in-out infinite}
  @keyframes slide{from{transform:translateX(-100%)}to{transform:translateX(300%)}}
  .card{background:#4b298c;border-radius:16px;padding:18px;color:#fff}
  .label{font-size:.9rem;font-weight:500;color:#e6d8ff}
  .big{font-size:3.2rem;line-height:1.05;font-weight:400;margin-top:2px}
  .figures{display:flex;gap:18px;flex-wrap:wrap;margin-top:8px;font-size:1rem;color:#e6d8ff}
  .figures b{font-size:1.45rem;font-weight:500;color:#fff;font-variant-numeric:tabular-nums}
  .chart{display:flex;align-items:flex-end;height:88px;margin-top:18px;gap:2px}
  .chart span{flex:1;background:#d6baff;min-height:1px}
  .range{margin-top:6px;font-size:.9rem;color:#e6d8ff}
  .avatar{width:48px;height:48px;border-radius:50%;object-fit:cover;flex:none;background:#ffffff10}
  .initial{display:grid;place-items:center;color:#fff;font-weight:600;font-size:1.15rem}
  .cover{width:48px;height:48px;border-radius:6px;overflow:hidden;flex:none;background:#ffffff14}
  .cover img{width:100%;height:100%;object-fit:cover}
  .lead{display:flex;align-items:center;gap:16px;padding:14px;border-radius:16px;background:#2a2433;text-align:left}
  .lead:hover{filter:brightness(1.12)}
  .lead .avatar{width:96px;height:96px}
  .lead .initial{font-size:2.4rem}
  .lead .col b{font-size:1.45rem;font-weight:600;color:#fff;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .ranking{display:flex;flex-direction:column;gap:6px;list-style:none;margin:0;padding:0}
  .rank{display:flex;align-items:center;gap:12px;width:100%;padding:10px 12px 10px 4px;border-radius:12px;text-align:left}
  .rank.top{background:#3a3149}
  .rank:not(:disabled):hover{filter:brightness(1.15)}
  .rank:disabled{cursor:default}
  .pos{width:2.2em;flex:none;text-align:right;font-variant-numeric:tabular-nums;font-weight:600;color:#fff}
  .col{flex:1;min-width:0;display:flex;flex-direction:column;gap:2px}
  .col b{font-weight:500;color:#fff;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:1rem}
  small{color:var(--color-requiem-muted);font-size:.875rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .meter{height:4px;margin-top:4px}
  .meter span{display:block;height:100%;border-radius:2px;background:var(--color-requiem-accent)}
  .recents{display:flex;flex-direction:column}
  /* The song row of #35: thumbnail, title and, under it, artist and when. */
  .recent{display:flex;align-items:center;gap:14px;min-height:72px;padding:10px 12px;border-radius:10px;text-align:left}
  .recent:hover{background:#ffffff0a}
  .recent .cover{width:52px;height:52px}
</style>

<script>
  // «En este equipo»: what was downloaded, which plays with the server away.
  import {sure} from '../lib/ask.js';
  import {locale,t,tr} from '../lib/i18n.js';
  import {desktop} from '../lib/native.js';
  import {size} from '../platform/desktop/kept.js';
  import {coverArtUrl} from '../lib/api.js';
  import {localRow} from '../lib/lists.js';
  import {playList} from '../lib/stores/playerStore.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import Cover from './Cover.svelte';
  import ShuffleToggle from './ShuffleToggle.svelte';
  import PlaylistDetail from './PlaylistDetail.svelte';
  const {state}=desktop.kept;
  let open=null;
  $: count=Object.values($state.songs).filter(s=>s==='done').length;
  // The list that is open shows the songs that arrive, and closes when it is removed.
  $: row=open&&$state.rows.find(r=>r.key===open.key);
  $: follow(row);
  function follow(now){if(!open)return;if(!now)open=null;else if(now.done!==open.done)void show(now);}
  const list=r=>({playlist:{kind:'local',id:r.id},mixed:{kind:'mixed',id:r.id}})[r.kind]||null;
  const from=r=>list(r)?{_playlist:list(r)}:{};
  async function show(r){const songs=await desktop.kept.songs(r.key);open={key:r.key,done:r.done,rows:songs.map(localRow)};}
  async function play(r=null){
    const songs=await desktop.kept.songs(r?.key??null);
    if(songs.length)playList(songs.map(s=>({...s,...(r?from(r):{}),_from:r?.title||tr('kept.all')})));
  }
  async function remove(r){
    if(!await sure(tr('kept.removeAsk',{name:r.title}),tr('common.remove')))return;
    try{await desktop.kept.remove(r.key);}catch{showToast(tr('kept.failedRemove'),'error');}
  }
</script>

{#if row}
  <div class="opened"><PlaylistDetail title={row.title} eyebrow={$t('kept.title')} description={row.subtitle} covers={row.coverArt?[coverArtUrl(row.coverArt,300)]:[]}
    meta={$t('kept.size',{songs:$t('common.songs',{count:row.done}),size:size(row.bytes,locale())})} rows={open.rows}
    context={list(row)} thumbs={row.kind!=='album'} on:back={()=>open=null}>
    <button slot="actions" class="round" aria-label={$t('kept.remove',{name:row.title})} title={$t('kept.remove',{name:row.title})} on:click={()=>remove(row)}><i aria-hidden="true" class="ph ph-trash"></i></button>
  </PlaylistDetail></div>
{:else}
<section class="kept">
  {#if !$state.rows.length}
    <div class="empty"><i aria-hidden="true" class="ph ph-arrow-circle-down"></i><b>{$t('kept.emptyTitle')}</b><p>{$t('kept.emptyHint')}</p></div>
  {:else}
    <div class="head">
      <p>{$t('kept.size',{songs:$t('common.songs',{count}),size:size($state.bytes,locale())})}</p>
      <button class="play" disabled={!count} on:click={()=>play()}><i aria-hidden="true" class="ph-fill ph-play"></i> {$t('offline.playAll')}</button><ShuffleToggle size="sm" />
    </div>
    {#if $state.problem}<p class="problem" role="status">{$t($state.problem==='disk'?'kept.disk':'kept.waiting')}</p>{/if}
    <ul>{#each $state.rows as r (r.key)}
      <li>
        <button class="open" on:click={()=>show(r)}>
          <span class="art"><Cover covers={r.coverArt?[coverArtUrl(r.coverArt,300)]:[]} variant={r.kind==='liked'?'liked':r.kind==='artist'?'artist':'plain'} size={96} /></span>
          <span class="text"><b>{r.title}</b><small>{[r.subtitle,r.done<r.total?$t('kept.progress',{done:r.done,total:r.total}):$t('common.songs',{count:r.total}),size(r.bytes,locale()),r.failed?$t('kept.errors',{count:r.failed}):''].filter(Boolean).join(' · ')}</small>
            {#if r.done+r.failed<r.total}<span class="bar"><span style:width="{100*r.done/r.total}%"></span></span>{/if}</span>
        </button>
        <button class="round" disabled={!r.done} aria-label={$t('offline.play',{name:r.title})} title={$t('track.play')} on:click={()=>play(r)}><i aria-hidden="true" class="ph-fill ph-play"></i></button>
        <button class="round" aria-label={$t('kept.remove',{name:r.title})} title={$t('kept.remove',{name:r.title})} on:click={()=>remove(r)}><i aria-hidden="true" class="ph ph-trash"></i></button>
      </li>
    {/each}</ul>
  {/if}
</section>
{/if}

<style>
  .kept{max-width:1100px;margin:0 auto;padding:16px 32px 32px}
  .opened{padding-top:12px}
  .head{display:flex;align-items:center;gap:12px;margin-bottom:12px}
  .head p{flex:1;color:var(--color-requiem-muted)}
  .play{display:flex;align-items:center;gap:8px;padding:9px 18px;border-radius:999px;background:var(--color-requiem-accent);color:#121015;font-weight:650}
  .play:disabled,.round:disabled{opacity:.4}
  .problem{padding:10px 14px;margin-bottom:12px;border-radius:10px;background:#ffffff0f;font-size:.9rem}
  li{display:flex;align-items:center;gap:4px;padding-right:8px;border-radius:10px}
  li:hover{background:#ffffff0a}
  .open{flex:1;min-width:0;display:flex;align-items:center;gap:14px;padding:8px;text-align:left}
  .art{width:56px;flex:none}
  .text{flex:1;min-width:0;display:flex;flex-direction:column;gap:3px}
  b{font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  small{color:var(--color-requiem-muted);font-size:.85rem}
  .bar{height:4px;max-width:320px;border-radius:4px;background:#ffffff1a;overflow:hidden}
  .bar span{display:block;height:100%;background:var(--color-requiem-accent)}
  .round{width:42px;height:42px;flex:none;border-radius:50%;display:grid;place-items:center;font-size:1.2rem;color:#ffffffb0}
  .round:hover:not(:disabled){color:#fff;background:#ffffff14}
  .empty{display:flex;flex-direction:column;align-items:center;gap:8px;padding:72px 16px;text-align:center;color:var(--color-requiem-muted)}
  .empty i{font-size:3rem}
  .empty b{color:#fff}
  .empty p{max-width:46ch}
</style>

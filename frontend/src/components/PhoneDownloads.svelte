<script>
  import {t,tr} from '../lib/i18n.js';
  import {onMount,createEventDispatcher} from 'svelte';
  import {mobile} from '../lib/native.js';
  import {nativeTrack} from '../lib/nativeTracks.js';
  import {coverArtUrl,artSize} from '../lib/api.js';
  import Cover from './Cover.svelte';
  import ShuffleToggle from './ShuffleToggle.svelte';
  import PhonePlayButton from './PhonePlayButton.svelte';
  import {playList,beginPlayRequest,offlineProblem} from '../lib/stores/playerStore.js';
  import {showToast} from '../lib/stores/toastStore.js';

  export let id=null, title='', tracks=[], embedded=false, kind='playlist';
  export let caption='';
  const dispatch=createEventDispatcher();
  const all={key:'all',get title(){return tr('offline.all');}};
  let rows=[],busy=false,loaded=false;
  async function refresh(){if(!document.hidden){rows=(await mobile.downloads()).rows;loaded=true;}}
  onMount(()=>{
    const update=()=>refresh().catch(()=>{});
    void update();
    const timer=setInterval(update,1800);
    return ()=>clearInterval(timer);
  });
  // What is still on its way to this library cannot be downloaded yet.
  $: here=tracks.filter(s=>!s._pending);
  $: selected=rows.find(row=>row.key===kind+':'+id);
  $: status=selected ? (selected.failed?$t('offline.retry'):$t('offline.onPhone',{done:selected.done,total:selected.total})) : $t(kind==='album'?'offline.album':'offline.playlist');
  $: caption=selected ? status : '';
  async function remove(row){
    busy=true;
    try{await mobile.unpin({key:row.key});await refresh();}
    catch{showToast(tr('offline.removeFailed'),'error');}
    finally{busy=false;}
  }
  async function pin(){
    busy=true;
    try{
      const result=await mobile.pin({id,kind,title,tracks:here});
      if(result.restricted)showToast(tr('offline.restricted'),'error');
      else await refresh();
    }
    catch{showToast(tr('offline.saveFailed'),'error');}
    finally{busy=false;}
  }
  async function open(row,start=false){
    try{
      const epoch=start?await beginPlayRequest():undefined;
      const result=await mobile.offlineTracks({key:row.key});
      const kind=row.key.split(':')[0];
      const context={from:row.title,playlist:['mixed','playlist'].includes(kind)?row.id:null,playlistKind:kind==='mixed'?'mixed':'local'};
      const automatic=new Set();
      const songs=result.songs.map(song=>nativeTrack(song,context,automatic));
      if(start && songs.length)playList(songs,epoch);
      else dispatch('collection',{row,songs});
    }catch{showToast(tr('offline.openFailed'),'error');}
  }
</script>

{#if $offlineProblem}<p role="alert">{$offlineProblem}</p>{/if}
{#if id}
  <button class="pin" aria-label={selected&&!selected.failed?$t('phone.downloaded'):status} title={status} disabled={busy || (!selected && !here.length)} on:click={()=>selected&&!selected.failed?remove(selected):pin()}>
    <i aria-hidden="true" class="ph {selected&&!selected.failed?'ph-check-circle':'ph-arrow-circle-down'}"></i>
  </button>
{:else}
  <section class="phone-downloads" class:embedded aria-label={$t('offline.section')}>
    {#if !embedded}<h2>{$t('offline.title')}</h2>{/if}
    {#if embedded && loaded && !rows.length}
      <div class="offline-empty"><i class="ph ph-cloud-slash"></i><b>{$t('offline.emptyTitle')}</b><small>{$t('offline.emptyHint')}</small></div>
    {/if}
    {#if embedded && rows.length}
      <div class="offline-actions">
        <ShuffleToggle/><PhonePlayButton label={$t('offline.playAll')} on:click={()=>open(all,true)} /><button class="all-songs" aria-label={$t('offline.all')} title={$t('offline.all')} on:click={()=>open(all)}><i class="ph ph-list"></i></button>
      </div>
      {#each rows as row (row.key)}
        <div class="flex items-center"><button class="offline-collection flex-1" on:click={()=>open(row,row.key.startsWith('song:'))}>
          <span class="art"><Cover covers={row.coverArt?[coverArtUrl(row.coverArt,artSize(48,96,300))]:[]} size={96}/></span>
          <span><b>{row.title}</b><small>{row.subtitle}</small><small>{row.failed ? $t('offline.errors',{count:row.failed}) : row.running ? $t('offline.running',{done:row.done,total:row.total}) : $t('offline.progress',{done:row.done,total:row.total})}</small></span>
        </button><button class="pin" aria-label={$t('offline.remove',{name:row.title})} disabled={busy} on:click={()=>remove(row)}><i class="ph ph-minus-circle"></i></button></div>
      {/each}
    {:else if !embedded}
    {#each [all,...rows] as row (row.key)}
      <div class="tile">
        <button class="open" on:click={()=>open(row)}>
          <span class="art"><Cover covers={row.coverArt?[coverArtUrl(row.coverArt,artSize(48,96,300))]:[]} size={96} /></span>
          <span>{row.title}{#if embedded && row.total}<small>{$t('offline.progress',{done:row.done,total:row.total})}</small>{/if}</span>
        </button>
        <button class="quick-play" aria-label={$t('offline.play',{name:row.title})} on:click={()=>open(row,true)}><i aria-hidden="true" class="ph-fill ph-play"></i></button>
      </div>
    {/each}{/if}
  </section>
{/if}
<style>
  .pin{height:48px;width:48px;display:grid;place-items:center;font-size:26px;color:#b3b3b3}
  .pin:disabled{color:#aaa}
  .phone-downloads{margin:0 0 24px}
  .embedded{padding:8px 16px}
  h2{font-size:22px;line-height:28px;font-weight:700;margin-bottom:12px}
  .tile{height:56px;display:flex;align-items:center;border-radius:6px;overflow:hidden;background:#ffffff14}
  .tile+.tile{margin-top:8px}
  .open{flex:1;min-width:0;display:flex;align-items:center;gap:8px;text-align:left;font-size:13px;line-height:16px;font-weight:700}
  .art{width:56px;flex:none}
  small{display:block;color:#aaa;font-weight:400}
  .quick-play{min-height:0;flex:none;width:32px;height:32px;border-radius:50%;margin:0 8px 0 4px;background:var(--color-requiem-accent);color:#1a1126;display:grid;place-items:center;font-size:.95rem}
</style>

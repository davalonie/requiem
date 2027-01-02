<script>
  import {sure} from '../lib/ask.js';
  import {uuid} from '../lib/uuid.js';
  import {t,tr} from '../lib/i18n.js';
  import {coverArtUrl} from '../lib/api.js';
  import ShuffleToggle from '../components/ShuffleToggle.svelte';
  import {isExternal} from '../lib/externalSongs.js';
  import {downloadItem,externalMenu,songMenu} from '../lib/trackActions.js';
  import {desktop,mobile} from '../lib/native.js';
  import KeepButton from '../components/KeepButton.svelte';
  import PhoneDownloads from '../components/PhoneDownloads.svelte';
  import {library as libApi} from '../lib/api.js';
  import {showContextMenu} from '../lib/stores/contextMenuStore.js';
  import {showPlaylistPicker} from '../lib/stores/playlistPickerStore.js';
  import {playNext} from '../lib/stores/playerStore.js';
  import PlaylistSearch from '../components/PlaylistSearch.svelte';
  import {uniqueAdditions,watchList} from '../lib/playlistEdits.js';
  import ShareDialog from '../components/ShareDialog.svelte';
  import {showToast} from '../lib/stores/toastStore.js';
  import {onDestroy,onMount} from 'svelte';
  import {api,entryTrack,toQueueTrack,fromQueueTrack} from '../lib/homelab.js';
  import {playList,playQueue,currentTrack} from '../lib/stores/playerStore.js';
  export let initialId=null;
  let playlists=[], selected=null, name='', error='', busy=false,filter='',sort='original',toolsOpen=false,touchStart=0;
  $: rows=(selected?.items||[]).map((item,i)=>({item,i})).filter(({item})=>`${item.track.title} ${item.track.artist}`.toLowerCase().includes(filter.toLowerCase())).sort((a,b)=>sort==='original'?a.i-b.i:a.item.track[sort].localeCompare(b.item.track[sort]));
  $: tracks=(selected?.items||[]).map(item=>({...entryTrack(item),_playlist:{kind:'mixed',id:selected.id},_from:selected.name}));
  // A copy kept on this computer takes the songs the list has now.
  $: if(desktop&&selected)desktop.kept.seen('mixed:'+selected.id,tracks.filter(s=>!isExternal(s)&&!s._pending));
  async function load(){playlists=(await api.playlists()).playlists;}
  async function act(fn){busy=true;error='';try{await fn();}catch(e){error=e.message;}finally{busy=false;}}
  onMount(()=>act(async()=>{await load();if(initialId){selected=await api.playlist(initialId);newName=selected.name;}}));
  async function save(next){selected=await api.save(next);newName=selected.name;await load();}
  // Every change is made on the list as it is now: somebody else may have it open too.
  async function change(edit){selected=await api.change(selected.id,edit);newName=selected.name;await load();}
  let sharing=false,newName='';
  // A shared list follows what the others do while it is open.
  async function follow(){
    if(!selected?.members||busy)return;
    const seen=selected;
    try{
      const now=await api.playlist(seen.id);
      if(selected!==seen||busy)return;
      if(newName===seen.name)newName=now.name;
      if(now.revision!==seen.revision||JSON.stringify(now)!==JSON.stringify(seen))selected=now;
    }catch(e){if(e.status===404&&selected===seen)error=e.message;}
  }
  onDestroy(watchList(follow));
  $: pending=(selected?.items||[]).filter(i=>i.pending).length;
  function move(i,d){
    const id=selected.items[i].id;
    void act(()=>change(p=>{
      const items=[...p.items],at=items.findIndex(e=>e.id===id);
      if(at<0||!items[at+d])return p;
      [items[at],items[at+d]]=[items[at+d],items[at]];return {...p,items};
    }));
  }
  async function addTracks(tracks){
    let result;
    await change(p=>{
      result=uniqueAdditions(p.items.map(i=>i.track),tracks,t=>`${t.source}:${t.source_id}`);
      return result.added.length?{...p,items:[...p.items,...result.added.map(track=>({id:uuid(),track}))]}:p;
    });
    showToast(tr('playlists.appended',{added:result.added.length,duplicates:result.duplicates}));}
  function menu(e,t,i){
    const entry=selected.items[i].id;
    const extra=[...(i>0?[{label:tr('mixed.up'),action:()=>move(i,-1)}]:[]),...(i<selected.items.length-1?[{label:tr('mixed.down'),action:()=>move(i,1)}]:[]),{label:tr('tracks.removeHere'),action:()=>act(()=>change(p=>({...p,items:p.items.filter(x=>x.id!==entry)})))}];
    if(mobile)return songMenu(e.currentTarget,tracks[i],{extra});
    if(t.source!=='navidrome')return externalMenu(e.currentTarget,t,extra);
    showContextMenu(e.currentTarget,[{label:tr('track.favourite'),icon:'ph ph-heart',action:()=>libApi('star',{id:t.source_id}).catch(e=>showToast(e.message,'error'))},
    {label:tr('track.playNext'),icon:'ph ph-queue',action:()=>playNext(toQueueTrack(t))},
    {label:tr('track.addPlaylist'),icon:'ph ph-playlist',action:()=>showPlaylistPicker([t])},
    ...[0,1,2,3,4,5].map(rating=>({label:rating?tr('mixed.rate',{count:rating}):tr('mixed.unrate'),action:()=>libApi('setRating',{id:t.source_id,rating}).then(()=>showToast(tr('mixed.rated'))).catch(e=>showToast(e.message,'error'))})),
    downloadItem(tracks[i]),...extra]);
  }
  function addCurrent(){return addTracks([fromQueueTrack($currentTrack)]);}
</script>
<section class="music-page">
  {#if !initialId}<h2>Playlists</h2>{/if}
  {#if error}<p role="alert" class="error">{error}</p><button disabled={busy} on:click={()=>act(async()=>{await load();selected=playlists.some(p=>p.id===selected?.id)?await api.playlist(selected.id):null;newName=selected?.name||'';})}>{$t('mixed.reload')}</button>{/if}
  {#if !initialId}<form class="actions" on:submit|preventDefault={()=>act(async()=>{await save({name,revision:0,items:[]});name='';})}>
    <label>{$t('mixed.new')}<input bind:value={name} required maxlength="150"></label><button disabled={busy}>{$t('mixed.create')}</button>
  </form>
  <div class="actions">{#each playlists as p}<button disabled={busy} on:click={()=>act(async()=>{selected=await api.playlist(p.id);newName=selected.name;})} aria-pressed={selected?.id===p.id}>{p.name} ({p.item_count??p.items?.length??0})</button>{/each}</div>
  {/if}
  {#if selected}
    {#if selected.coverArt}<img src={coverArtUrl(selected.coverArt,256)} alt={$t('mixed.cover')} width="96" height="96">{/if}
    <div class="music-card">
      <div role="group" aria-label={$t('tracks.controls')} on:touchstart={e=>touchStart=e.touches[0].clientY} on:touchend={e=>{if(e.changedTouches[0].clientY-touchStart>55)toolsOpen=true;}}>
        {#if toolsOpen}<input aria-label={$t('mixed.filter')} bind:value={filter} placeholder={$t('mixed.filter')}><label>{$t('tracks.sort')}<select bind:value={sort}><option value="original">{$t('mixed.original')}</option><option value="title">{$t('tracks.byTitle')}</option><option value="artist">{$t('tracks.byArtist')}</option></select></label>{/if}
        <h2>{selected.name}</h2><p>{$t('common.songs',{count:selected.items.length})}</p>
        {#if selected.members}<p>{$t('share.with',{names:selected.members.join(', ')})}</p>{/if}
        {#if pending}<p role="status">{$t('share.pending',{count:pending})}</p>{/if}<button aria-expanded={toolsOpen} on:click={()=>toolsOpen=!toolsOpen}>{$t('tracks.searchSort')}</button>
      </div>
      <details><summary>{$t('mixed.edit')}</summary>
      <label>{$t('mixed.name')}<input disabled={busy} bind:value={newName} maxlength="150"></label>
      <div class="actions">
        <button disabled={busy} on:click={()=>newName.trim()&&act(()=>change(p=>({...p,name:newName.trim()})))}>{$t('mixed.saveName')}</button>
        <button disabled={busy||!$currentTrack} on:click={()=>act(addCurrent)}>{$t('mixed.addCurrent')}</button>
        <button disabled={busy} on:click={()=>act(async()=>{const r=await api.export(selected);error=tr('mixed.exported',{exported:r.exported,omitted:r.omitted});})}>{$t('mixed.export')}</button>
        <button disabled={busy} on:click={()=>sharing=true}>{$t('share.menu')}</button>
        <button disabled={busy} on:click={async()=>{if(await sure(tr(selected.members?'share.leaveConfirm':'mixed.deleteConfirm',{name:selected.name}),tr(selected.members?'share.leaveShort':'playlists.delete')))void act(async()=>{await api.remove(selected);selected=null;await load();});}}>{$t(selected.members?'share.leave':'playlists.deletePlaylist')}</button>
      </div>
      {#key selected.id}<PlaylistSearch onAdd={addTracks} />{/key}
      </details>
      <div class="actions"><button disabled={!tracks.length} on:click={()=>playList(tracks)}>{$t('track.play')}</button>
        <ShuffleToggle />
        {#if desktop}<KeepButton kind="mixed" id={selected.id} title={selected.name} cover={selected.coverArt} songs={tracks} />{/if}
        {#if mobile}<PhoneDownloads kind="mixed" id={selected.id} title={selected.name} {tracks} />{/if}
      </div>
      {#each rows as {item,i} (item.id)}
        <div class="music-row"><button on:click={()=>playQueue(tracks,i)}>{i+1}. {item.track.title}<small>{item.track.artist}</small></button>
          <div class="actions">
            <button aria-label={$t('search.options',{title:item.track.title})} on:click={e=>menu(e,item.track,i)}>⋮</button>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</section>
{#if sharing&&selected}<ShareDialog playlist={{kind:'mixed',id:selected.id,name:selected.name,members:selected.members}} on:close={()=>{sharing=false;void act(async()=>{selected=await api.playlist(selected.id);await load();});}} />{/if}

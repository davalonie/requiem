<script>
  import {t,tr} from '../lib/i18n.js';
  import {coverArtUrl} from '../lib/api.js';
  import ShuffleToggle from '../components/ShuffleToggle.svelte';
  import {externalMenu,songMenu} from '../lib/trackActions.js';
  import {mobile} from '../lib/native.js';
  import PhoneDownloads from '../components/PhoneDownloads.svelte';
  import {library as libApi,streamUrl} from '../lib/api.js';
  import {showContextMenu} from '../lib/stores/contextMenuStore.js';
  import {showPlaylistPicker} from '../lib/stores/playlistPickerStore.js';
  import {playNext} from '../lib/stores/playerStore.js';
  import PlaylistSearch from '../components/PlaylistSearch.svelte';
  import {uniqueAdditions} from '../lib/playlistEdits.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import {onMount} from 'svelte';
  import {api,toQueueTrack,fromQueueTrack} from '../lib/homelab.js';
  import {playList,playQueue,currentTrack} from '../lib/stores/playerStore.js';
  export let initialId=null;
  let playlists=[], selected=null, name='', error='', busy=false,filter='',sort='original',toolsOpen=false,touchStart=0;
  $: rows=(selected?.items||[]).map((item,i)=>({item,i})).filter(({item})=>`${item.track.title} ${item.track.artist}`.toLowerCase().includes(filter.toLowerCase())).sort((a,b)=>sort==='original'?a.i-b.i:a.item.track[sort].localeCompare(b.item.track[sort]));
  $: tracks=(selected?.items||[]).map(({track})=>({...toQueueTrack(track),_playlist:{kind:'mixed',id:selected.id},_from:selected.name}));
  async function load(){playlists=(await api.playlists()).playlists;}
  async function act(fn){busy=true;error='';try{await fn();}catch(e){error=e.message;}finally{busy=false;}}
  onMount(()=>act(async()=>{await load();if(initialId)selected=await api.playlist(initialId);}));
  async function save(next){selected=await api.save(next);await load();}
  function move(i,d){const items=[...selected.items];[items[i],items[i+d]]=[items[i+d],items[i]];void act(()=>save({...selected,items}));}
  async function addTracks(tracks){const result=uniqueAdditions(selected.items.map(i=>i.track),tracks,t=>`${t.source}:${t.source_id}`);if(result.added.length)await save({...selected,items:[...selected.items,...result.added.map(track=>({id:crypto.randomUUID(),track}))]});showToast(tr('playlists.appended',{added:result.added.length,duplicates:result.duplicates}));}
  function menu(e,t,i){
    const extra=[...(i>0?[{label:tr('mixed.up'),action:()=>move(i,-1)}]:[]),...(i<selected.items.length-1?[{label:tr('mixed.down'),action:()=>move(i,1)}]:[]),{label:tr('tracks.removeHere'),action:()=>act(()=>save({...selected,items:selected.items.filter((_,n)=>n!==i)}))}];
    if(mobile)return songMenu(e.currentTarget,tracks[i],{extra});
    if(t.source!=='navidrome')return externalMenu(e.currentTarget,t,extra);
    showContextMenu(e.currentTarget,[{label:tr('track.favourite'),icon:'ph ph-heart',action:()=>libApi('star',{id:t.source_id}).catch(e=>showToast(e.message,'error'))},
    {label:tr('track.playNext'),icon:'ph ph-queue',action:()=>playNext(toQueueTrack(t))},
    {label:tr('track.addPlaylist'),icon:'ph ph-playlist',action:()=>showPlaylistPicker([t])},
    ...[0,1,2,3,4,5].map(rating=>({label:rating?tr('mixed.rate',{count:rating}):tr('mixed.unrate'),action:()=>libApi('setRating',{id:t.source_id,rating}).then(()=>showToast(tr('mixed.rated'))).catch(e=>showToast(e.message,'error'))})),
    ...(mobile?[]:[{label:tr('track.downloadFile'),action:()=>{const a=document.createElement('a');a.href=streamUrl(t.source_id);a.download=t.title;a.click();}}]),...extra]);
  }
  function addCurrent(){return addTracks([fromQueueTrack($currentTrack)]);}
</script>
<section class="music-page">
  {#if !initialId}<h2>Playlists</h2>{/if}
  {#if error}<p role="alert" class="error">{error}</p><button disabled={busy} on:click={()=>act(async()=>{await load();selected=playlists.some(p=>p.id===selected?.id)?await api.playlist(selected.id):null;})}>{$t('mixed.reload')}</button>{/if}
  {#if !initialId}<form class="actions" on:submit|preventDefault={()=>act(async()=>{await save({name,revision:0,items:[]});name='';})}>
    <label>{$t('mixed.new')}<input bind:value={name} required maxlength="150"></label><button disabled={busy}>{$t('mixed.create')}</button>
  </form>
  <div class="actions">{#each playlists as p}<button disabled={busy} on:click={()=>act(async()=>selected=await api.playlist(p.id))} aria-pressed={selected?.id===p.id}>{p.name} ({p.item_count??p.items?.length??0})</button>{/each}</div>
  {/if}
  {#if selected}
    {#if selected.coverArt}<img src={coverArtUrl(selected.coverArt,256)} alt={$t('mixed.cover')} width="96" height="96">{/if}
    <div class="music-card">
      <div role="group" aria-label={$t('tracks.controls')} on:touchstart={e=>touchStart=e.touches[0].clientY} on:touchend={e=>{if(e.changedTouches[0].clientY-touchStart>55)toolsOpen=true;}}>
        {#if toolsOpen}<input aria-label={$t('mixed.filter')} bind:value={filter} placeholder={$t('mixed.filter')}><label>{$t('tracks.sort')}<select bind:value={sort}><option value="original">{$t('mixed.original')}</option><option value="title">{$t('tracks.byTitle')}</option><option value="artist">{$t('tracks.byArtist')}</option></select></label>{/if}
        <h2>{selected.name}</h2><p>{$t('common.songs',{count:selected.items.length})}</p><button aria-expanded={toolsOpen} on:click={()=>toolsOpen=!toolsOpen}>{$t('tracks.searchSort')}</button>
      </div>
      <details><summary>{$t('mixed.edit')}</summary>
      <label>{$t('mixed.name')}<input disabled={busy} bind:value={selected.name} maxlength="150"></label>
      <div class="actions">
        <button disabled={busy} on:click={()=>act(()=>save(selected))}>{$t('mixed.saveName')}</button>
        <button disabled={busy||!$currentTrack} on:click={()=>act(addCurrent)}>{$t('mixed.addCurrent')}</button>
        <button disabled={busy} on:click={()=>act(async()=>{const r=await api.export(selected);error=tr('mixed.exported',{exported:r.exported,omitted:r.omitted});})}>{$t('mixed.export')}</button>
        <button disabled={busy} on:click={()=>{if(confirm(tr('mixed.deleteConfirm',{name:selected.name})))void act(async()=>{await api.remove(selected);selected=null;await load();});}}>{$t('playlists.deletePlaylist')}</button>
      </div>
      {#key selected.id}<PlaylistSearch onAdd={addTracks} />{/key}
      </details>
      <div class="actions"><button disabled={!tracks.length} on:click={()=>playList(tracks)}>{$t('track.play')}</button>
        <ShuffleToggle />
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

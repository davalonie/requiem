<script>
  import {t,tr} from '../lib/i18n.js';
  import MaterialIcon from '../components/MaterialIcon.svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import {desktop,mobile,mobileImport} from '../lib/native.js';
  import PhonePlaylist from '../components/PhonePlaylist.svelte';
  import LibraryPlaylist from '../components/LibraryPlaylist.svelte';
  import {onMount} from 'svelte';
  import {unsent} from '../lib/stores/connection.js';
  import {currentView,showView} from '../lib/stores/viewStore.js';
  import {stopPreview} from '../lib/stores/playerStore.js';
  import {api} from '../lib/homelab.js';
  import MixedPlaylists from './MixedPlaylists.svelte';
  import { call, getSession, library as libApi, coverArtUrl, artSize } from '../lib/api.js';
  import Cover from '../components/Cover.svelte';
  import {createEventDispatcher} from 'svelte';
  const dispatch=createEventDispatcher();
  import PlaylistSearch from '../components/PlaylistSearch.svelte';
  import PhoneAddSongs from '../components/PhoneAddSongs.svelte';
  import {appendLocal,replaceLocal} from '../lib/playlistEdits.js';
  import ShareDialog from '../components/ShareDialog.svelte';
  import {showToast} from '../lib/stores/toastStore.js';
  import ImportReview from '../components/ImportReview.svelte';
  import TrackList from '../components/TrackList.svelte';
  import { showContextMenu } from '../lib/stores/contextMenuStore.js';
  import { activeImport } from '../lib/stores/importStore.js';
  import {importWorkState} from '../lib/importHistory.js';

  let stack = [{ type: 'playlists', label: 'Playlists' }];
  let playlists = [];
  let playlistFilter = '';
  let songs = [];
  let detailCover = null, detailOwner = null;
  let loading = true;
  let error = '';
  let stale = false, loadGeneration = 0;

  // Dialogs
  let createOpen = false;
  let createName = '';
  let createDialogEl;
  let renameOpen = false;
  let renameId = '';
  let renameKind = 'local';
  let renameCurrentName = '';
  let renameName = '';
  let renameDialogEl;
  let songPickerOpen = false;
  let songPickerPlaylistId = '';
  let songPickerPlaylistName = '';
  let spDialogEl;

  // Import playlist
  let importOpen = false;
  let importDialogEl;
  let reloadedFor = null;      // import id we've already refreshed playlists for

  // When the tracked import finishes, refresh the playlist list once.
  $: if ($activeImport?.status === 'done' && reloadedFor !== $activeImport.importId) {
    reloadedFor = $activeImport.importId;
    loadPlaylists();
  }

  $: top = stack[stack.length - 1];
  $: dispatch('detail',stack.length>1);
  $: filteredPlaylists = playlistFilter
    ? playlists.filter(p => p.name.toLowerCase().includes(playlistFilter.toLowerCase()))
    : playlists;
  // On the phone, as in the app: the server's order, mixed lists last, and no sort menu.
  let playlistSort=mobile?'server':'recent';
  $: sortedPlaylists=[...filteredPlaylists].sort((a,b)=>(a.kind==='mixed')-(b.kind==='mixed')||(playlistSort==='name'?a.name.localeCompare(b.name,'es'):playlistSort==='size'?(b.songCount||0)-(a.songCount||0):playlistSort==='server'?0:String(b.changed||b.updated||'').localeCompare(String(a.changed||a.updated||''))));
  $: top, loadCurrent();

  async function loadCurrent() {
    const generation = ++loadGeneration;
    loading = true; error = ''; stale = false;
    try {
      if (top.type === 'playlists') await loadPlaylists();
      else if (top.type === 'playlist') await loadPlaylist(top.id);
    } catch (e) { if (generation === loadGeneration) error = e.message; }
    finally { if (generation === loadGeneration) loading = false; }
  }

  async function loadPlaylists() {
    const generation = loadGeneration;
    function publish(local, mixed) {
      if (generation !== loadGeneration || top.type !== 'playlists') return;
      playlists=[...local.map(p=>({...p,kind:'local'})),...mixed.map(p=>({...p,kind:'mixed',songCount:p.item_count,changed:new Date(p.updated*1000).toISOString()}))];
    }
    if (!mobile) {
      const [r,m] = await Promise.all([libApi('getPlaylists'),api.playlists()]);
      publish(r.playlists?.playlist || [],m.playlists);
      return;
    }
    const cached = (await mobile.playlists({cached:true})).playlists;
    if (cached && generation === loadGeneration) { publish(cached,[]); loading=false; }
    const mixes = api.playlists().then(r=>r.playlists).catch(()=>[]);
    try {
      const {playlists:local} = await mobile.playlists({});
      publish(local,await mixes);
      if (generation === loadGeneration) { stale=false; error=''; }
    } catch(e) {
      if (!cached) throw e;
      publish(cached,await mixes);
      if (generation === loadGeneration) stale=true;
    }
  }
  // What was changed without a connection has reached the server: what is on screen is read again.
  let waited=0;
  $: {if($unsent.size<waited)void loadCurrent();waited=$unsent.size;}

  async function loadPlaylist(id) {
    const generation = loadGeneration;
    function publish(list) {
      if (generation !== loadGeneration || top.id !== id) return;
      detailCover=list.coverArt;detailOwner=list.owner;
      songs=list.entry || [];
    }
    if (!mobile) {
      const list=(await libApi('getPlaylist',{id})).playlist;
      publish(list); desktop?.kept.seen('playlist:'+id,list.entry||[]);
      return;
    }
    const cached = (await mobile.playlists({id,cached:true})).playlist;
    if (cached && generation === loadGeneration) { publish(cached); loading=false; }
    try { publish((await mobile.playlists({id})).playlist); if (generation===loadGeneration) stale=false; }
    catch(e) { if (!cached) throw e; if (generation===loadGeneration) stale=true; }
  }

  onMount(()=>{let first=true;return currentView.subscribe(view=>{if(first){first=false;return;}if(['library','playlists'].includes(view)&&top?.type==='playlists')void loadPlaylists().catch(e=>error=e.message);});});

  function push(item) { stack = [...stack, item]; }
  function goTo(idx) { stack = stack.slice(0, idx + 1); }

  let picker, artworkTarget;
  async function chooseCover(p){
    if (mobile) {
      try { if (!(await mobileImport.pickCover({kind:p.kind,id:p.id})).cancelled) await loadPlaylists(); }
      catch(e){ showToast(e.message,'error'); }
      return;
    }
    artworkTarget=p;picker.value='';picker.click();
  }
  async function uploadCover(){
    const file=picker.files?.[0], p=artworkTarget;
    if(!file||!p)return;
    if(file.size>8*1024*1024){showToast(tr('playlists.coverTooBig'),'error');return;}
    try{
      await call(`/api/playlist-covers/${p.kind}/${encodeURIComponent(p.id)}`,{method:'PUT',body:file,headers:{'Content-Type':file.type||'application/octet-stream'}});
      await loadPlaylists();
    }catch(e){showToast(e.detail||e.message,'error');}
  }

  let sharing=null;
  async function shared(saved){
    const from=sharing;sharing=null;
    if(!saved)return;
    // A Navidrome playlist that was open is now another one.
    if(top.type==='playlist'&&top.id===from.id)stack=[stack[0],{type:'mixed',id:saved.id,label:saved.name}];
    else await loadPlaylists().catch(e=>error=e.message);
  }

  function askRename(p) { renameId = p.id; renameKind = p.kind; renameCurrentName = p.name; renameName = p.name; renameOpen = true; renameDialogEl?.showModal(); }
  async function removeMixed(p) {
    if (!confirm(tr(p.members ? 'share.leaveConfirm' : 'mixed.deleteConfirm', {name: p.name}))) return;
    try { await api.remove(await api.playlist(p.id)); await loadPlaylists(); }
    catch (e) { showToast(e.message, 'error'); }
  }
  const openLocal=()=>({kind:'local',id:top.id,name:top.label});
  $: mine=top.type==='playlist'&&detailOwner===getSession()?.username;

  function openDots(e, p) {
    e.stopPropagation();
    if(p.kind==='mixed'){
      showContextMenu(e.currentTarget,[{label:tr('playlists.changeCover'),icon:'ph ph-image',action:()=>chooseCover(p)},
        {label:tr('playlists.rename'),icon:'ph ph-pencil',micon:'edit',action:()=>askRename(p)},
        {label:tr('share.menu'),icon:'ph ph-user-plus',micon:'person_add',action:()=>sharing=p},
        null,
        {label:tr(p.members?'share.leave':'playlists.deletePlaylist'),icon:'ph ph-trash',micon:'delete',danger:true,action:()=>removeMixed(p)}]);return;
    }
    const rename = () => askRename(p);
    const remove = async () => {
      if (!confirm(tr('playlists.deleteConfirm', {name: p.name}))) return;
      try { await libApi('deletePlaylist', { id: p.id }); await loadPlaylists(); }
      catch (e) { showToast(e.message, 'error'); }
    };
    // On the phone, the app's playlist menu (PlaylistsScreen): cover, rename and, apart, delete.
    if (mobile) {
      showContextMenu(e.currentTarget, [
        ...(p.owner===getSession()?.username?[{label:tr('playlists.changeCover'),action:()=>chooseCover(p)}]:[]),
        {label:tr('playlists.rename'),micon:'edit',action:rename},
        ...(p.owner===getSession()?.username?[{label:tr('share.menu'),micon:'person_add',action:()=>sharing=p}]:[]),
        null,
        {label:tr('playlists.delete'),micon:'delete',danger:true,action:remove},
      ]);
      return;
    }
    showContextMenu(e.currentTarget, [
      ...(p.owner===getSession()?.username?[{label:tr('playlists.changeCover'),icon:"ph ph-image",action:()=>chooseCover(p)}]:[]),
      { label: tr('playlists.addSongs'), icon: 'ph ph-plus-circle', action: () => openSongPicker(p.id, p.name) },
      { label: tr('playlists.changeName'), icon: 'ph ph-pencil', action: rename },
      ...(p.owner===getSession()?.username?[{label:tr('share.menu'),icon:'ph ph-user-plus',action:()=>sharing=p}]:[]),
      null,
      { label: tr('playlists.deletePlaylist'), icon: 'ph ph-trash', danger: true, action: remove },
    ]);
  }

  async function createPlaylist() {
    const name = createName.trim();
    if (!name) return;
    try { await libApi('createPlaylist', { name }); }
    catch (e) { showToast(e.message, 'error'); return; }
    createDialogEl?.close();
    createOpen = false;
    createName = '';
    await loadPlaylists();
  }

  async function renamePlaylist() {
    const name = renameName.trim();
    if (!name || name === renameCurrentName) { renameDialogEl?.close(); renameOpen = false; return; }
    try {
      if (renameKind === 'mixed') await api.change(renameId, p => ({...p, name}));
      else await libApi('updatePlaylist', { playlistId: renameId, name });
    } catch (e) { showToast(e.message, 'error'); return; }
    renameDialogEl?.close();
    renameOpen = false;
    await loadPlaylists();
  }

  async function openSongPicker(plId, plName) {
    if(mobile){ phoneAdder={id:plId,name:plName}; return; }
    songPickerPlaylistId = plId;
    songPickerPlaylistName = plName;
    songPickerOpen = true;
    spDialogEl?.showModal();
  }

  // The phone editor saves each song on its own; the lists are read again when it closes.
  let phoneAdder=null;
  async function phoneAdderClosed(){
    const plId=phoneAdder?.id;phoneAdder=null;
    if(top.id===plId) await loadPlaylist(plId); else await loadPlaylists();
  }

  async function addLocal(tracks){
    const result=await appendLocal(songPickerPlaylistId,tracks.map(t=>t.source_id));
    showToast(tr('playlists.appended',{added:result.added,duplicates:result.duplicates}));
    if(top.type==='playlist')await loadPlaylist(top.id);
  }
  async function moveSong(index,delta){
    const before=songs.map(s=>s.id), after=[...before];
    [after[index],after[index+delta]]=[after[index+delta],after[index]];
    try{await replaceLocal(top.id,before,after);await loadPlaylist(top.id);}catch(e){error=e.message;}
  }

  // Called from Biblioteca's «Nueva playlist» and «Importar playlist».
  export function openCreate(){createName='';createOpen=true;createDialogEl?.showModal();}
  export function openImport(){if(mobile){showView('import-review');return;}importOpen=true;importDialogEl?.showModal();}
  let mixedDialogEl,mixedName='',mixedError='';
  function openCreateMixed(){mixedName='';mixedError='';mixedDialogEl?.showModal();}
  async function createMixed(){
    const name=mixedName.trim();if(!name)return;
    try{const made=await api.save({name,revision:0,items:[]});mixedDialogEl?.close();await loadPlaylists();push({type:'mixed',id:made.id,label:made.name});}
    catch(e){mixedError=e.message;}
  }
  function hideImport(){importOpen=false;importDialogEl?.close();}
  function reopenImport(){openImport();}

</script>

<input hidden type="file" accept="image/jpeg,image/png,image/webp" bind:this={picker} on:change={uploadCover}>
<div use:pullRefresh={loadCurrent} class="playlist-pane w-full max-w-5xl mx-auto p-4 md:p-8" class:drilled={mobile && stack.length>1}>

  <!-- Breadcrumb -->
  {#if !mobile && stack.length > 1}
    <div class="flex items-center gap-2 text-sm text-requiem-muted mb-6 flex-wrap">
      {#each stack as crumb, i}
        {#if i < stack.length - 1}
          <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
          <span class="cursor-pointer hover:text-requiem-text transition-colors" on:click={() => goTo(i)} on:keydown={e=>{if(e.key==='Enter')goTo(i);}} role="link" tabindex="0">{crumb.label}</span>
          <i class="ph ph-caret-right text-xs"></i>
        {:else}
          <span class="text-requiem-text font-medium">{crumb.label}</span>
        {/if}
      {/each}
    </div>
  {/if}

  {#if stale}<p role="status" class="text-sm text-requiem-muted">{$t('playlists.staleCopy')} <button class="p-2" on:click={loadCurrent}>{$t('playlists.refresh')}</button></p>{/if}
  {#if loading}
    <div class="flex items-center justify-center py-20 opacity-50">
      <i class="ph ph-circle-notch text-4xl animate-spin-slow"></i>
    </div>
  {:else if error}
    <div class="flex flex-col items-center justify-center py-20 text-red-400">
      <i class="ph ph-warning-circle text-5xl mb-4"></i><p>{error}</p><button class="p-3" on:click={loadCurrent}>{$t('common.retry')}</button>
    </div>
  {:else if top.type === 'playlists'}
    <div class="toolbar">
      <label class="filter"><MaterialIcon name="search" />
        <input type="search" bind:value={playlistFilter} aria-label={$t('playlists.filter')} placeholder={$t(mobile?'playlists.filterPhone':'playlists.filter')}></label>
    </div>
    {#if !mobile}    <label class="sort"><i aria-hidden="true" class="ph ph-arrows-down-up"></i><span class="sr-only">{$t('playlists.sort')}</span>
      <select bind:value={playlistSort} aria-label={$t('playlists.sort')}>
        <option value="recent">{$t('playlists.recent')}</option><option value="name">{$t('playlists.byName')}</option><option value="size">{$t('playlists.bySize')}</option>
      </select></label>
{/if}
    <ul class="lists">
      {#if !playlistFilter}
        <li><button class="list" on:click={()=>dispatch('favorites')}>
          <span class="art"><Cover variant="liked" /></span>
          <span class="text"><b>{$t('lists.liked')}</b>{#if !mobile}<small>{$t('playlists.likedHint')}</small>{/if}</span>
          {#if !mobile}<i aria-hidden="true" class="ph ph-caret-right chevron"></i>{/if}</button></li>
      {/if}
      {#each sortedPlaylists as p (p.kind+p.id)}
        <li><button class="list" aria-label={$t('home.open',{name:p.name})} on:click={() => push({ type: p.kind==='mixed'?'mixed':'playlist', id: p.id, label: p.name })}>
            {#if p.kind==='mixed'&&!p.coverArt&&!(p.members&&p.covers?.length)}<span class="art mixed"><i aria-hidden="true" class="ph ph-playlist"></i></span>
            {:else}<span class="art"><Cover covers={p.coverArt?[coverArtUrl(p.coverArt,artSize(48,96))]:(p.covers||[])} size={96} /></span>{/if}
            <span class="text"><b>{p.name}</b><small>{#if $unsent.has(p.kind+':'+p.id)}<i class="ph ph-cloud-arrow-up" role="img" aria-label={$t('playlists.unsent')} title={$t('playlists.unsent')}></i> {/if}{p.members?$t('share.with',{names:p.members.join(', ')})+' · ':p.kind==='mixed'?$t('playlists.withExternal'):mobile?'':$t('playlists.playlist')}{$t('common.songs',{count:p.songCount || 0})}</small></span></button>
          <button class="more" aria-label={$t('search.options',{title:p.name})} on:click={e => openDots(e, p)}><MaterialIcon name="more_vert" /></button></li>
      {/each}
      {#if !mobile && !playlistFilter}
        <li><button class="list" on:click={openCreateMixed}>
          <span class="art mixed"><i aria-hidden="true" class="ph ph-plus"></i></span>
          <span class="text"><b>{$t('playlists.newMixed')}</b><small>{$t('playlists.newMixedHint')}</small></span></button></li>
      {/if}
    </ul>
    {#if !sortedPlaylists.length}
      <p class="none">{playlistFilter?$t('playlists.noMatch',{filter:playlistFilter}):$t('playlists.none')}</p>
    {/if}
  {:else if top.type === 'mixed'}
    <!-- On the phone a mixed list opens the same screen as any other playlist. -->
    {#if mobile}{#key top.id}<LibraryPlaylist id={top.id} title={top.label} kind="mixed" on:back={()=>goTo(0)} />{/key}
    {:else}{#key top.id}<MixedPlaylists initialId={top.id||null} />{/key}{/if}
  {:else if top.type === 'playlist'}
    {#if mobile}
      <PhonePlaylist title={top.label} {songs} playlistId={top.id} cover={detailCover} onRefresh={()=>loadPlaylist(top.id)} on:back={()=>goTo(0)}
        menu={mine?anchor=>showContextMenu(anchor,[{label:tr('share.menu'),micon:'person_add',action:()=>sharing=openLocal()}]):null}>
        {#if $unsent.has('local:'+top.id)}<p role="status" class="text-sm text-requiem-muted"><i aria-hidden="true" class="ph ph-cloud-arrow-up"></i> {$t('playlists.unsent')}</p>{/if}
        <button class="add-song" on:click={()=>openSongPicker(top.id,top.label)}><i class="ph ph-plus"></i>{$t('playlists.addHere')}</button>
      </PhonePlaylist>
    {:else}
    {#if detailCover?.startsWith('requiem-art-')}<img src={coverArtUrl(detailCover,256)} alt={$t('playlists.coverOf',{name:top.label})} width="96" height="96">{/if}
    <div class="flex justify-end gap-2 mb-2">
      {#if mine}<button on:click={() => sharing=openLocal()}
        class="flex items-center gap-2 px-4 py-2 bg-white/5 hover:bg-white/10 text-sm font-medium rounded-xl transition-colors">
        <i aria-hidden="true" class="ph ph-user-plus text-sm"></i> {$t('share.menu')}
      </button>{/if}
      <button on:click={() => openSongPicker(top.id, top.label)}
        class="flex items-center gap-2 px-4 py-2 bg-white/5 hover:bg-white/10 text-sm font-medium rounded-xl transition-colors">
        <i class="ph ph-plus text-sm"></i> {$t('playlists.addSongs')}
      </button>
    </div>
    {#if !songs.length}
      <p class="text-center py-12 text-requiem-muted">{$t('playlists.empty')}</p>
    {:else}
      <details class="mb-4"><summary>{$t('playlists.reorder')}</summary>{#each songs as song,i}<div class="flex items-center gap-3 p-2"><span class="flex-1 truncate">{i+1}. {song.title}</span><button aria-label={$t('playlists.moveUp',{title:song.title})} disabled={i===0} on:click={()=>moveSong(i,-1)}>↑</button><button aria-label={$t('playlists.moveDown',{title:song.title})} disabled={i===songs.length-1} on:click={()=>moveSong(i,1)}>↓</button></div>{/each}</details>
      <TrackList {songs} playlistName={top.label} playlistId={top.id} keep={{kind:'playlist',id:top.id,title:top.label,cover:detailCover}} onRefresh={() => loadPlaylist(top.id)} />
    {/if}
    {/if}
  {/if}
</div>

<!-- Create playlist dialog -->
<dialog bind:this={createDialogEl} on:close={() => { createOpen = false; }}
  class="bg-requiem-surface text-requiem-text border border-white/10 rounded-2xl p-6 min-w-[320px] max-w-[90vw] shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-xs">
  <h3 class="text-lg font-semibold mb-4 flex items-center gap-2">
    <i class="ph-fill ph-playlist text-requiem-accent"></i> {$t('playlists.new')}
  </h3>
  <input type="text" bind:value={createName} placeholder={$t('playlists.name')} autofocus
    on:keydown={e => { if (e.key === 'Enter') createPlaylist(); }}
    class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 mb-5 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 border border-white/10">
  <div class="flex gap-3 justify-end">
    <button on:click={() => createDialogEl?.close()} class="px-5 py-2.5 bg-white/5 hover:bg-white/10 rounded-xl text-sm font-medium transition-colors">{$t('common.cancel')}</button>
    <button on:click={createPlaylist} class="px-5 py-2.5 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg rounded-xl text-sm font-semibold transition-colors">{$t('playlists.create')}</button>
  </div>
</dialog>

<!-- Rename dialog -->
<dialog bind:this={renameDialogEl} on:close={() => { renameOpen = false; }}
  class="bg-requiem-surface text-requiem-text border border-white/10 rounded-2xl p-6 min-w-[320px] max-w-[90vw] shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-xs">
  <h3 class="text-lg font-semibold mb-4">{$t('playlists.changeName')}</h3>
  <input type="text" bind:value={renameName}
    on:keydown={e => { if (e.key === 'Enter') renamePlaylist(); }}
    class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 mb-5 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 border border-white/10">
  <div class="flex gap-3 justify-end">
    <button on:click={() => renameDialogEl?.close()} class="px-5 py-2.5 bg-white/5 hover:bg-white/10 rounded-xl text-sm font-medium transition-colors">{$t('common.cancel')}</button>
    <button on:click={renamePlaylist} class="px-5 py-2.5 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg rounded-xl text-sm font-semibold transition-colors">{$t('common.save')}</button>
  </div>
</dialog>

{#if sharing}<ShareDialog playlist={sharing} on:close={e=>shared(e.detail)} />{/if}

{#if phoneAdder}<PhoneAddSongs id={phoneAdder.id} name={phoneAdder.name} on:close={phoneAdderClosed} />{/if}

<!-- Song picker dialog -->
<dialog bind:this={spDialogEl} on:close={() => { songPickerOpen = false; }}
  class="bg-requiem-surface text-requiem-text border border-white/10 rounded-2xl p-0 w-[90vw] max-w-lg shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-xs overflow-hidden">
  <div class="p-4"><h3>{$t('playlists.addSongsTo',{name:songPickerPlaylistName})}</h3>{#key songPickerPlaylistId}<PlaylistSearch localOnly={true} onAdd={addLocal} />{/key}<button class="p-3" on:click={()=>spDialogEl?.close()}>{$t('common.close')}</button></div>
</dialog>

<!-- Import playlist: a full screen on a phone, as in the app; a window on wider screens -->
{#if !mobile}<dialog bind:this={importDialogEl} on:close={() => { importOpen = false; stopPreview(); }} class="import-dialog" aria-labelledby="import-title">
  <header class="import-bar">
    <button class="import-back" aria-label={$t('playlists.importBack')} title={$t('common.return')} on:click={hideImport}><i aria-hidden="true" class="ph ph-arrow-left"></i></button>
    <h2 id="import-title">{$t('playlists.import')}</h2>
  </header>
  <div class="import-body">
    <ImportReview visible={importOpen} onRefresh={loadPlaylists} onOpenPending={()=>{hideImport();showView('manual-inbox');}}
      onImportAll={()=>{hideImport();showView('import-all');}} />
  </div>
</dialog>{/if}

<!-- New mixed list (web only: lists with external songs are made here) -->
<dialog bind:this={mixedDialogEl}
  class="bg-requiem-surface text-requiem-text border border-white/10 rounded-2xl p-6 min-w-[320px] max-w-[90vw] shadow-2xl backdrop:bg-black/70 backdrop:backdrop-blur-xs">
  <form on:submit|preventDefault={createMixed}>
    <h3 class="text-lg font-semibold mb-4">{$t('playlists.newMixed')}</h3>
    <input type="text" bind:value={mixedName} required maxlength="150" placeholder={$t('playlists.listName')} aria-label={$t('playlists.listName')}
      class="w-full bg-white/5 border border-white/10 rounded-xl px-4 py-3 text-sm mb-4 focus:outline-hidden focus:border-requiem-accent/50">
    {#if mixedError}<p class="text-red-400 text-sm mb-3" role="alert">{mixedError}</p>{/if}
    <div class="flex gap-3 justify-end">
      <button type="button" on:click={()=>mixedDialogEl?.close()} class="px-5 py-2.5 bg-white/5 hover:bg-white/10 rounded-xl text-sm font-medium">{$t('common.cancel')}</button>
      <button disabled={!mixedName.trim()} class="px-5 py-2.5 bg-requiem-accent text-requiem-bg rounded-xl text-sm font-semibold disabled:opacity-50">{$t('playlists.create')}</button>
    </div>
  </form>
</dialog>

<!-- Re-entry pill: shows while an import is tracked but the dialog is closed -->
{#if $activeImport && importWorkState($activeImport).pending && !importOpen}
  <button on:click={reopenImport}
    class="fixed bottom-24 right-6 z-40 flex items-center gap-2 px-4 py-3 rounded-full bg-requiem-surface border border-white/10 shadow-2xl hover:bg-white/10 transition-colors">
    {#if $activeImport.status === 'running'}
      <i aria-hidden="true" class="ph ph-circle-notch text-requiem-accent animate-spin-slow"></i>
      <span class="text-sm font-medium">Importando {$activeImport.current}/{$activeImport.total}</span>
    {:else}
      <i aria-hidden="true" class="ph ph-clock-countdown text-requiem-accent"></i>
      <span class="text-sm font-medium">{importWorkState($activeImport).label}</span>
    {/if}
  </button>
{/if}

<style>
  .toolbar{display:flex;gap:8px;align-items:center;margin-bottom:10px}
  .filter{flex:1;min-width:0;display:flex;align-items:center;gap:8px;background:#ffffff14;border-radius:8px;padding:0 12px;height:42px;color:var(--color-requiem-muted)}
  .filter input{flex:1;min-width:0;background:transparent;border:0;outline:0;color:var(--color-requiem-text);font-size:.95rem}
  .filter:focus-within{outline:2px solid var(--color-requiem-accent)}
  .sort{display:inline-flex;align-items:center;gap:6px;color:var(--color-requiem-text);font-size:.9rem;font-weight:600;margin:4px 0 6px}
  .sort select{background:transparent;border:0;color:inherit;font:inherit;padding:6px 2px}
  .sort option{background:#1f1c26}
  .sr-only{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)}
  .lists{list-style:none;margin:0;padding:0}
  .lists li{display:flex;align-items:center}
  .list{flex:1;min-width:0;display:flex;align-items:center;gap:14px;padding:7px 6px;border-radius:8px;text-align:left}
  .list:hover,.list:focus-visible{background:#ffffff0d}
  .art{width:60px;height:60px;flex-shrink:0;display:block}
  .art.mixed{display:grid;place-items:center;border-radius:8px;background:#ffffff14;color:var(--color-requiem-muted);font-size:1.7rem}
  .text{flex:1;min-width:0;display:flex;flex-direction:column}
  .text b{font-weight:500;font-size:1.02rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .text small{color:var(--color-requiem-muted);font-size:.85rem}
  .chevron{color:var(--color-requiem-muted)}
  .more{width:44px;height:44px;display:grid;place-items:center;border-radius:50%;color:var(--color-requiem-muted);font-size:1.3rem;flex-shrink:0}
  .more:hover{color:#fff;background:#ffffff14}
  .none{color:var(--color-requiem-muted);padding:32px 8px;text-align:center}
  .import-dialog{margin:0;padding:0;border:0;width:100vw;max-width:100vw;height:100dvh;max-height:100dvh;background:var(--color-requiem-bg,#121015);color:var(--color-requiem-text);display:none;flex-direction:column}
  .import-dialog[open]{display:flex}
  .import-dialog::backdrop{background:#000b}
  @media(min-width:768px){.import-dialog{margin:auto;width:min(640px,92vw);height:auto;max-height:88vh;border-radius:20px;background:#1a1720;border:1px solid #ffffff1a;box-shadow:0 20px 60px #000a}}
  .import-bar{display:flex;align-items:center;gap:6px;padding:calc(8px + env(safe-area-inset-top,0px)) 8px 4px;flex:none}
  .import-bar h2{font-size:1.5rem;font-weight:700;color:#fff}
  .import-back{width:44px;height:44px;display:grid;place-items:center;border-radius:50%;font-size:1.4rem}
  .import-back:hover{background:#ffffff14}
  .import-body{flex:1;min-height:0;overflow-y:auto;padding:4px 16px calc(24px + env(safe-area-inset-bottom,0px))}
</style>

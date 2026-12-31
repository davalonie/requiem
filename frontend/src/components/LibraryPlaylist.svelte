<script>
  import {t,tr} from '../lib/i18n.js';
  // A playlist of the library on the phone, opened from Inicio or from Biblioteca: one screen for
  // Navidrome playlists and for mixed lists (library and external songs). Cover, search and order,
  // «Añadir a esta lista» and song menus are the same; a mixed list adds the options of the app's
  // MixedDetail (add the song that plays, rename, export, delete) and moves its songs up and down.
  import {createEventDispatcher,onDestroy,onMount,tick} from 'svelte';
  import {get} from 'svelte/store';
  import {mobile} from '../lib/native.js';
  import {api,entryTrack,fromQueueTrack} from '../lib/homelab.js';
  import {getSession} from '../lib/api.js';
  import {currentTrack} from '../lib/stores/playerStore.js';
  import {showContextMenu} from '../lib/stores/contextMenuStore.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import PhonePlaylist from './PhonePlaylist.svelte';
  import PhoneAddSongs from './PhoneAddSongs.svelte';
  import ShareDialog from './ShareDialog.svelte';
  import {watchList} from '../lib/playlistEdits.js';
  import {unsent} from '../lib/stores/connection.js';

  export let id;
  export let title='';
  export let kind='local';
  const dispatch=createEventDispatcher();
  /** What the phone keeps of it, to show until the list is read and when it cannot be. */
  export let songs=[];
  let cover=null,adding=false,token=0,busy=false;
  let mine=false;            // a Navidrome playlist of this person, who can share it
  let mixed=null;            // the stored mixed list, with its revision
  let sharing=false;
  let dialog=null,dialogEl,newName='',nameField;

  async function load(){
    const turn=++token;
    if(kind==='mixed'){
      try{
        const list=await api.playlist(id);
        if(turn===token)show(list);
      }catch(e){if(!songs.length)showToast(e.message,'error');}
      return;
    }
    const publish=list=>{if(turn!==token||!list)return;mine=list.owner===getSession()?.username;songs=list.entry||[];cover=list.coverArt||null;title=list.name||title;};
    const cached=(await mobile.playlists({id,cached:true}).catch(()=>({}))).playlist;
    publish(cached);
    try{publish((await mobile.playlists({id})).playlist);}
    catch(e){if(!cached&&!songs.length)showToast(e.message,'error');}
  }
  function show(list){
    mixed=list;title=list.name;cover=list.coverArt||null;
    songs=list.items.map(entryTrack);
  }
  // A shared list follows what the others do while it is open.
  async function follow(){
    if(!mixed?.members||busy||dialog)return;
    const turn=token;
    try{const now=await api.playlist(id);if(turn===token&&!busy&&JSON.stringify(now)!==JSON.stringify(mixed))show(now);}
    catch{/* The next look says. */}
  }
  if(kind==='mixed')onDestroy(watchList(follow));
  $: pending=(mixed?.items||[]).filter(i=>i.pending).length;
  onMount(load);
  // What was changed without a connection has just reached the server: the list may have others' changes too.
  $: waiting=$unsent.has(kind+':'+id);
  let waited=false;
  $: {if(waited&&!waiting)void load();waited=waiting;}
  function added(){adding=false;void load();}

  // Every change reads the list again first, so a change made elsewhere is never overwritten.
  async function change(edit,done=''){
    if(busy)return;busy=true;
    try{mixed=await api.change(id,edit);if(done)showToast(done);}
    catch(e){showToast(e.message,'error');}
    finally{busy=false;await load();}
  }
  const key=t=>`${t.source}:${t.source_id}`;
  function append(track,p){return p.items.some(i=>key(i.track)===key(track))?p:{...p,items:[...p.items,{id:crypto.randomUUID(),track}]};}
  // By entry, not by place: somebody else may have moved the songs since they were drawn.
  function move(entry,d){return change(p=>{
    const items=[...p.items],i=items.findIndex(e=>e.id===entry);
    if(i<0||!items[i+d])return p;
    [items[i],items[i+d]]=[items[i+d],items[i]];return {...p,items};
  });}
  const rowMenu=kind==='mixed'?(song,i)=>{const entry=mixed?.items[i]?.id;return [
    {label:tr('list.up'),disabled:i===0||busy,action:()=>move(entry,-1)},
    {label:tr('list.down'),disabled:i===songs.length-1||busy,action:()=>move(entry,1)},
    {label:tr('list.remove'),micon:'remove_circle_outline',disabled:busy,action:()=>change(p=>({...p,items:p.items.filter(e=>e.id!==entry)}))},
  ];}:null;

  // «Añadir canciones» writes into the mixed list instead of a Navidrome playlist.
  const mixedStore={
    ids:async()=>(await api.playlist(id)).items.filter(i=>i.track.source==='navidrome').map(i=>i.track.source_id),
    append:song=>api.change(id,p=>append(fromQueueTrack(song),p)),
    removeLast:songId=>api.change(id,p=>{
      const at=p.items.map(i=>key(i.track)).lastIndexOf('navidrome:'+songId);
      return at>=0?{...p,items:p.items.filter((_,n)=>n!==at)}:p;
    }),
  };

  function headMenu(anchor){
    const now=get(currentTrack);
    showContextMenu(anchor,[
      {label:tr('list.addPlaying'),disabled:busy||!now,action:()=>change(p=>append(fromQueueTrack(now),p),tr('list.songAdded'))},
      {label:tr('playlists.rename'),micon:'edit',disabled:busy,action:()=>ask('rename')},
      {label:tr('share.menu'),micon:'person_add',disabled:busy||!mixed,action:()=>sharing=true},
      {label:tr('list.export'),disabled:busy,action:exportCopy},
      {label:tr(mixed?.members?'share.leave':'playlists.deletePlaylist'),micon:'delete',danger:true,disabled:busy,action:()=>ask('delete')},
    ]);
  }
  const localMenu=anchor=>showContextMenu(anchor,[{label:tr('share.menu'),micon:'person_add',action:()=>sharing=true}]);
  // Sharing a Navidrome playlist makes it another one: whoever opened this screen opens that.
  function shared(saved){sharing=false;if(kind!=='mixed'&&saved)dispatch('shared',saved);else void load();}
  async function exportCopy(){
    busy=true;
    try{const p=await api.playlist(id),r=await api.export(p);showToast(tr('mixed.exported',{exported:r.exported,omitted:r.omitted}));}
    catch(e){showToast(e.message,'error');}
    finally{busy=false;}
  }
  async function ask(which){
    dialog=which;newName=title;
    await tick();dialogEl?.showModal();
    if(which==='rename')nameField?.select();
  }
  function closeDialog(){dialogEl?.close();dialog=null;}
  async function confirm(){
    const which=dialog;closeDialog();
    if(which==='rename'&&newName.trim())await change(p=>({...p,name:newName.trim()}));
    if(which==='delete'){
      busy=true;
      try{await api.remove(await api.playlist(id));dispatch('back');}
      catch(e){showToast(e.message,'error');}
      finally{busy=false;}
    }
  }
</script>

<PhonePlaylist {title} {songs} playlistId={id} {cover} {kind} {rowMenu} menu={kind==='mixed'?headMenu:mine?localMenu:null} onRefresh={load} on:back={()=>dispatch('back')}>
  {#if mixed?.members}<p class="shared">{$t('share.with',{names:mixed.members.join(', ')})}</p>{/if}
  {#if waiting}<p class="shared" role="status"><i aria-hidden="true" class="ph ph-cloud-arrow-up"></i> {$t('playlists.unsent')}</p>{/if}
  {#if pending}<p class="shared" role="status">{$t('share.pending',{count:pending})}</p>{/if}
  <button class="add-song" on:click={()=>adding=true}><i class="ph ph-plus"></i>{$t('playlists.addHere')}</button>
</PhonePlaylist>
{#if adding}<PhoneAddSongs {id} name={title} list={kind==='mixed'?mixedStore:null} on:close={added} />{/if}
{#if sharing}<ShareDialog playlist={{kind,id,name:title,members:mixed?.members}} on:close={e=>shared(e.detail)} />{/if}

{#if dialog}
  <!-- The app's AlertDialog: rounded panel, title, a field when renaming, text buttons at the end. -->
  <dialog bind:this={dialogEl} class="alert" on:close={()=>dialog=null}>
    <h2>{dialog==='rename'?$t('list.renameTitle'):mixed?.members?$t('share.leaveConfirm',{name:title}):$t('list.deleteTitle')}</h2>
    {#if dialog==='rename'}
      <label class="name"><span>{$t('mixed.name')}</span><input bind:this={nameField} bind:value={newName} maxlength="150" on:keydown={e=>e.key==='Enter'&&confirm()}></label>
    {/if}
    <div class="buttons">
      <button on:click={closeDialog}>{$t('common.cancel')}</button>
      <button disabled={dialog==='rename'&&!newName.trim()} on:click={confirm}>{$t(dialog==='rename'?'common.save':mixed?.members?'share.leaveShort':'playlists.delete')}</button>
    </div>
  </dialog>
{/if}

<style>
  .shared{color:#bbb;font-size:13px;line-height:18px;margin-bottom:4px}
  .alert{margin:auto;width:min(560px,calc(var(--page-w,100vw) - 48px));padding:24px;border:0;border-radius:28px;background:#242424;color:#eee}
  .alert::backdrop{background:#00000052}
  h2{font-size:24px;line-height:32px;font-weight:400;margin-bottom:16px}
  .name{position:relative;display:block;margin-bottom:8px}
  .name span{position:absolute;top:-8px;left:12px;padding:0 4px;background:#242424;font-size:12px;line-height:16px;color:#c4a3ff}
  .name input{width:100%;height:56px;padding:0 16px;border:2px solid #c4a3ff;border-radius:4px;background:transparent;font-size:16px;color:#eee;outline:0}
  .buttons{display:flex;justify-content:flex-end;gap:8px;margin-top:16px}
  .buttons button{height:40px;padding:0 12px;border-radius:20px;font-size:14px;font-weight:500;letter-spacing:.1px;color:#c4a3ff}
  .buttons button:disabled{opacity:.38}
</style>

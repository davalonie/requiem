<script>
  import {t,tr} from '../lib/i18n.js';
  // «Compartir»: who can have this playlist, by name. A tap shares it; a Navidrome playlist becomes
  // a shared one the first time.
  import {createEventDispatcher,onMount} from 'svelte';
  import {api} from '../lib/homelab.js';
  import {moveDownload} from '../lib/sharedDownloads.js';
  import {showToast} from '../lib/stores/toastStore.js';
  /** {kind:'mixed'|'local', id, name, members} */
  export let playlist;
  const dispatch=createEventDispatcher();
  let dialog,people=null,error='',busy='',current={...playlist},changed=null;
  $: members=new Set(current.members||[]);
  onMount(()=>{dialog.showModal();void load();});
  async function load(){
    error='';
    try{people=(await api.people()).people;}catch(e){error=e.message;}
  }
  async function share(name){
    if(busy)return;busy=name;error='';
    try{
      const saved=await (current.kind==='mixed'?api.share(current.id,name):api.shareLocal(current.id,name));
      if(current.kind!=='mixed')await moveDownload(current.id,saved);
      current={...current,...saved,kind:'mixed'};changed=current;
      showToast(tr('share.done',{name}));
    }catch(e){error=e.message;}
    finally{busy='';}
  }
</script>
<dialog bind:this={dialog} aria-labelledby="share-title" on:cancel={e=>{if(busy)e.preventDefault();}} on:close={()=>dispatch('close',changed)}>
  <h2 id="share-title">{$t('share.title',{name:playlist.name})}</h2>
  <p>{$t('share.hint')}</p>
  <!-- Until Navidrome removes one person's link without the others' (#44). -->
  <p class="keep">{$t('share.keep')}</p>
  {#if playlist.kind!=='mixed'&&!changed}<p>{$t('share.convert')}</p>{/if}
  {#if error}<p role="alert" class="error">{error}</p>{/if}
  {#if people}
    <ul>{#each people as name (name)}
      <li><span>{name}</span><button disabled={!!busy||members.has(name)} on:click={()=>share(name)}>{$t(members.has(name)?'share.has':busy===name?'share.sharing':'share.share')}</button></li>
    {/each}</ul>
    {#if !people.length}<p>{$t('share.nobody')}</p>{/if}
  {:else if error}<button on:click={load}>{$t('common.retry')}</button>
  {:else}<p role="status">{$t('share.loading')}</p>{/if}
  <div class="end"><button disabled={!!busy} on:click={()=>dialog.close()}>{$t('common.close')}</button></div>
</dialog>
<style>
  dialog{margin:auto;width:min(480px,calc(var(--page-w,100vw) - 48px));max-height:80vh;padding:24px;border:0;border-radius:28px;background:#242424;color:#eee}
  dialog::backdrop{background:#000000b3}
  h2{font-size:22px;line-height:30px;margin-bottom:8px;overflow-wrap:anywhere}
  p{color:#bbb;font-size:14px;line-height:20px;margin-bottom:8px}
  .keep{color:#eee}
  .error{color:#f2b8b5}
  li{display:flex;align-items:center;gap:12px;min-height:52px}
  li span{flex:1;min-width:0;overflow:hidden;text-overflow:ellipsis}
  button{height:40px;padding:0 12px;border-radius:20px;font-size:14px;font-weight:500;color:#c4a3ff}
  button:disabled{opacity:.5}
  .end{display:flex;justify-content:flex-end;margin-top:12px}
</style>

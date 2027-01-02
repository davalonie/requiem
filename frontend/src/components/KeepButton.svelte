<script>
  // Keeps a list on this computer, says how it goes and, once it is here, removes it.
  import {sure} from '../lib/ask.js';
  import {t,tr} from '../lib/i18n.js';
  import {desktop} from '../lib/native.js';
  import {isExternal} from '../lib/externalSongs.js';
  import {showToast} from '../lib/stores/toastStore.js';
  export let kind;
  export let id;
  export let title='';
  export let subtitle='';
  export let cover=null;
  export let songs=[];
  /** Only the icon, among other round buttons. */
  export let icon=false;
  const {state}=desktop.kept;
  let busy=false;
  $: row=$state.rows.find(r=>r.key===`${kind}:${id}`);
  $: own=songs.filter(s=>!isExternal(s)&&!s._pending);
  $: running=row&&row.done+row.failed<row.total;
  $: label=!row?$t('kept.keep'):running?$t('kept.running',{done:row.done,total:row.total}):row.failed?$t('kept.retry',{count:row.failed}):$t('kept.kept');
  $: look=!row?'ph-arrow-circle-down':running?'ph-circle-notch animate-spin-slow':row.failed?'ph-warning-circle':'ph-check-circle';
  async function press(){
    const away=row&&(running||!row.failed);
    if(away&&!await sure(tr('kept.removeAsk',{name:title}),tr('common.remove')))return;
    busy=true;
    try{
      if(away)await desktop.kept.remove(row.key);
      else{
        await desktop.kept.keep({kind,id,title,subtitle,cover,songs:own});
        if(own.length<songs.length)showToast(tr('kept.outside'),'info');
      }
    }catch{showToast(tr(away?'kept.failedRemove':'kept.failedSave'),'error');}
    finally{busy=false;}
  }
</script>

{#if id}
  <button class:icon class:wide={!icon} class:on={row&&!running&&!row.failed} disabled={busy||(!row&&!own.length)} aria-label={icon?label:null}
    title={row?label:$t('kept.keepHint')} on:click={press}><i aria-hidden="true" class="ph {look}"></i>{#if !icon} {label}{/if}</button>
{/if}

<style>
  button{display:inline-flex;align-items:center;gap:.4rem}
  .wide{padding:.65rem 1rem;border:1px solid #ffffff30;border-radius:2rem;min-height:44px;background:#ffffff08}
  .wide:hover{background:#ffffff16}
  .icon{width:44px;height:44px;flex:none;border-radius:50%;justify-content:center;font-size:1.55rem;color:#ffffffb0}
  .icon:hover:not(:disabled){color:#fff;background:#ffffff12}
  .on i{color:var(--color-requiem-accent)}
  button:disabled{opacity:.45}
</style>

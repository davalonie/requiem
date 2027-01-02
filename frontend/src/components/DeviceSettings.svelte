<script>
  import {locale,t,tr} from '../lib/i18n.js';
  import {onMount} from 'svelte';
  import {mobile} from '../lib/native.js';
  import {currentView} from '../lib/stores/viewStore.js';
  import {APP_NAME} from '../lib/brand.js';

  export let fmtBytes;
  let state, busy=false, error='', request=0;
  async function load(){
    if ($currentView!=='settings' || document.hidden) return;
    const id=++request;
    try{const result=await mobile.deviceSettings();if(id===request){state=result;error='';}}
    catch{if(id===request)error=tr('device.readFailed');}
  }
  async function change(setting,value){
    if(busy)return;
    busy=true;
    try{await mobile.changeDeviceSetting({setting,value});await load();}
    catch{error=tr('device.applyFailed');}
    finally{busy=false;}
  }
  onMount(()=>{
    const stop=currentView.subscribe(view=>{if(view==='settings')void load();});
    document.addEventListener('visibilitychange',load);
    return ()=>{stop();document.removeEventListener('visibilitychange',load);};
  });
  $: dateFormat=($t, new Intl.DateTimeFormat(locale(),{weekday:'short',day:'numeric',month:'short',hour:'2-digit',minute:'2-digit'}));
  const known=(prefix,value)=>{const key=`${prefix}.${value}`;const text=tr(key);return text===key?value:text;};
</script>

{#if error}<p class="error" role="alert">{error} <button on:click={load}>{$t('common.retry')}</button></p>{/if}
{#if state}
  <!-- What the iPhone does not have is not in its answer. -->
  <h2>{$t(state.cacheMb?'device.cache':'offline.title')}</h2>
  <div class="card pad">
    {#if state.cacheMb}
    <p class="muted">{$t('device.cacheHint')}</p>
    <p>{$t('device.cacheUse',{used:fmtBytes(state.cacheBytes),total:state.cacheMb/1024})}</p>
    <div class="segmented" role="group" aria-label={$t('device.cacheLimit')}>
      {#each [1,2,4,8] as gb}<button aria-pressed={state.cacheMb===gb*1024} class:on={state.cacheMb===gb*1024} disabled={busy} on:click={()=>change('cacheMb',gb*1024)}>{gb} GB</button>{/each}
    </div>
    <p class="muted">{$t('device.cacheLater')}</p>
    <button class="device-switch" role="switch" aria-checked={state.wifi} disabled={busy} on:click={()=>change('wifi',!state.wifi)}>
      <span>{$t('device.wifi')}<small>{$t('device.wifiHint')}</small></span>
      <span class="switch" class:on={state.wifi} aria-hidden="true"><span></span></span>
    </button>
    <button class="outline" disabled={busy} on:click={()=>change('clearCache')}>{$t('device.clearCache')}</button>
    {/if}
    <p class="muted">{$t('device.offline',{count:state.offlineCount,size:fmtBytes(state.offlineBytes)})}</p>
    <button class="outline" disabled={busy||!state.offlineCount} on:click={()=>change('removeOffline')}>{$t('device.removeOffline')}</button>
  </div>
  <h2>{$t('device.saver')}</h2>
  <div class="card pad">
    <div class="segmented" role="group" aria-label={$t('device.saver')}>
      {#each [['no',$t('device.saverNo')],['datos',$t('device.saverData')],['siempre',$t('device.saverAlways')]] as [v,label]}<button class:on={state.saver===v} aria-pressed={state.saver===v} disabled={busy} on:click={()=>change('saver',v)}>{label}</button>{/each}
    </div>
    <p class="muted">{$t('device.saverHint')}</p>
    {#if state.mobileBytes!=null}<p>{$t('device.month',{app:APP_NAME,mobile:fmtBytes(state.mobileBytes),wifi:fmtBytes(state.wifiBytes)})}</p>{/if}
  </div>
  {#if state.connections}
  <h2>Android Auto</h2>
  <div class="card pad">
    <p class="muted">{$t('device.autoHint',{app:APP_NAME})}</p>
    <p>{$t(state.restricted?'device.restricted':state.optimized?'device.optimized':'device.unrestricted',{app:APP_NAME})}</p>
    {#if state.restricted||state.optimized}<button class="outline" on:click={()=>change('appSettings')}>{$t('device.openSettings',{app:APP_NAME})}</button>{/if}
    <b>{$t('device.connections')}</b>
    {#each state.connections as c}<small>{dateFormat.format(c.at)} · {($t,known('device.controller',c.name))} {($t,known('device.event',c.event))}</small>{:else}<small>{$t('device.noConnections')}</small>{/each}
  </div>
  {/if}
{/if}

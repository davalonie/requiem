<script>
  // «Mas», as in the app: your activity and your account. Downloads only show up here when one has failed.
  import {onMount,createEventDispatcher} from 'svelte';
  import {currentView,showView} from '../lib/stores/viewStore.js';
  import {getSession,listDownloads} from '../lib/api.js';
  import {loadManualInbox} from '../lib/manualInbox.js';
  import {loadRecovery} from '../lib/recover.js';
  import {t} from '../lib/i18n.js';
  export let asSheet=false;
  const dispatch=createEventDispatcher();
  function navigate(view){dispatch('navigate');showView(view);}
  const account=getSession()?.username||'';
  let failures=0,pending=0,recovery=null;
  async function refresh(){
    const [jobs,inbox,lost]=await Promise.allSettled([listDownloads(),loadManualInbox(),loadRecovery()]);
    if(lost.status==='fulfilled')recovery=lost.value;
    // Cancelled by the user does not count: only what went wrong and can be retried.
    if(jobs.status==='fulfilled')failures=(jobs.value.downloads||[]).filter(d=>d.status==='error'||d.status==='timeout').length;
    if(inbox.status==='fulfilled')pending=(inbox.value.items||[]).filter(i=>i.status!=='saved').length;
  }
  onMount(()=>{if(asSheet){void refresh();return;}return currentView.subscribe(view=>{if(view==='more')void refresh();});});
</script>

<section class="more" class:sheet={asSheet}>
  <header><h1>{$t('nav.more')}</h1>{#if account}<p><i aria-hidden="true" class="ph ph-user-circle"></i> {account}</p>{/if}</header>

  <h2>{$t('more.activity')}</h2>
  <div class="group">
    <button class="item" on:click={()=>navigate('listening')}>
      <i aria-hidden="true" class="ph ph-chart-bar lead"></i>
      <span><b>{$t('more.listening')}</b><small>{$t('more.listeningHint')}</small></span>
      <i aria-hidden="true" class="ph ph-caret-right go"></i>
    </button>
    <button class="item" on:click={()=>navigate('manual-inbox')}>
      <i aria-hidden="true" class="ph ph-plus lead"></i>
      <span><b>{$t('more.pending')}</b><small>{pending?$t('more.pendingCount',{count:pending}):$t('more.pendingNone')}</small></span>
      <i aria-hidden="true" class="ph ph-caret-right go"></i>
    </button>
    {#if recovery?.missing||recovery?.waiting||recovery?.failed.length}
      <button class="item" on:click={()=>navigate('recover')}>
        <i aria-hidden="true" class="ph ph-arrow-counter-clockwise lead"></i>
        <span><b>{$t('recover.title')}</b><small>{recovery.state==='running'?$t('recover.going',{count:recovery.waiting}):$t('recover.missing',{count:recovery.missing||recovery.failed.length})}</small></span>
        <i aria-hidden="true" class="ph ph-caret-right go"></i>
      </button>
    {/if}
    {#if failures}
      <button class="item" on:click={()=>navigate('jobs')}>
        <i aria-hidden="true" class="ph ph-download-simple lead warn"></i>
        <span><b>{$t('more.failed',{count:failures})}</b><small>{$t('more.failedHint')}</small></span>
        <i aria-hidden="true" class="ph ph-caret-right go"></i>
      </button>
    {/if}
  </div>

  <h2>{$t('more.accountSettings')}</h2>
  <div class="group">
    <button class="item" on:click={()=>navigate('settings')}>
      <i aria-hidden="true" class="ph ph-gear lead"></i>
      <span><b>{$t('more.settings')}</b><small>{$t('more.settingsHint')}</small></span>
      <i aria-hidden="true" class="ph ph-caret-right go"></i>
    </button>
  </div>
</section>

<style>
  .more{max-width:760px;margin:0 auto;padding:1.25rem 1rem 7rem}
  header{display:flex;align-items:baseline;justify-content:space-between;gap:1rem;margin-bottom:.5rem}
  h1{font-size:2rem;font-weight:800;color:#fff}
  header p{color:var(--color-requiem-muted);font-size:.9rem;display:flex;align-items:center;gap:.35rem}
  h2{margin:1.5rem 0 .5rem .25rem;font-size:.78rem;letter-spacing:.08em;text-transform:uppercase;font-weight:700;color:var(--color-requiem-muted)}
  .group{background:#ffffff0a;border-radius:14px;overflow:hidden}
  .item{display:flex;align-items:center;gap:.9rem;width:100%;padding:.9rem 1rem;text-align:left;cursor:pointer;min-height:64px}
  .item:hover{background:#ffffff0c}
  .group>*+*{border-top:1px solid #ffffff0f}
  .lead{font-size:1.45rem;color:var(--color-requiem-accent);flex:none}
  .lead.warn{color:#ffb4a8}
  .item>span{flex:1;min-width:0;display:flex;flex-direction:column;gap:.15rem}
  b{font-weight:600;color:#fff}
  small{color:var(--color-requiem-muted);font-size:.82rem;line-height:1.3}
  .go{color:var(--color-requiem-muted);flex:none}
  .sheet{padding:0;max-width:none}
  .sheet header{margin:0;padding:12px 16px}
  .sheet h1{font-size:20px;font-weight:600;line-height:28px}
  .sheet h2{font-size:12px;line-height:16px;letter-spacing:.5px;font-weight:500;margin:18px 16px 6px;color:#eee9}
  .sheet .group{background:transparent;border-radius:0}
  .sheet .item{min-height:56px;padding:16px;gap:16px;border:0;border-bottom:1px solid #ffffff0f}
  .sheet b{font-size:16px;line-height:24px;font-weight:400;letter-spacing:.5px}
  .sheet .lead{color:#eeeb;font-size:24px}
  .sheet small,.sheet .go,.sheet header p{display:none}
</style>

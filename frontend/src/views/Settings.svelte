<script>
  // Ajustes y cuenta, in the same order as the app: Reproduccion, Servidor, Buscar, Biblioteca, Cuenta. The phone-only
  // sections of the app (cache, data saving, music on the phone, Android Auto) have nothing to set in a browser.
  import {sure} from '../lib/ask.js';
  import DeviceSettings from '../components/DeviceSettings.svelte';
  import AccountsPanel from '../components/AccountsPanel.svelte';
  import SwitchRow from '../components/SwitchRow.svelte';
  import UpdatesPanel from '../components/UpdatesPanel.svelte';
  import AudioCachePanel from '../components/AudioCachePanel.svelte';
  import BlocksPanel from '../components/BlocksPanel.svelte';
  import {desktop,mobile} from '../lib/native.js';
  import {dataSaver,setDataSaver,knowsNetwork} from '../lib/playback/copies.js';
  import {onMount} from 'svelte';
  import {getSession,setSession,logout,me,rescan as requestRescan,library as libApi,getStats} from '../lib/api.js';
  import {rescanResult,rescanFailure} from '../lib/libraryStatus.js';
  import {closePlayer,continueSimilar,saveContinueSimilar,setShuffleMode} from '../lib/stores/playerStore.js';
  import {SEARCH_SOURCE_KEY,searchSource as readSource} from '../lib/searchSource.js';
  import {shuffleMode} from '../lib/shuffleMode.js';
  import {APP_NAME} from '../lib/brand.js';
  import {choice,choose,locale,t,tr,useSystemLanguages} from '../lib/i18n.js';
  import {markReopenSettings} from '../lib/stores/viewStore.js';
  // The phone's own texts (notifications, Android Auto) follow the same choice.
  async function setLanguage(value){
    choose(value);
    if(mobile)markReopenSettings();
    const result=await mobile?.changeDeviceSetting({setting:'language',value}).catch(()=>null);
    if(result?.system)useSystemLanguages([result.system]);
  }
  const session=getSession();
  let source=readSource();
  async function setSource(s){
    try { if(mobile) await mobile.changeDeviceSetting({setting:'searchSource',value:s}); source=s;localStorage.setItem(SEARCH_SOURCE_KEY,s); }
    catch { similarError=tr('settings.sourceError'); }
  }

  let shuffleError='';
  async function chooseShuffle(mode){shuffleError='';try{await setShuffleMode(mode);}catch{shuffleError=tr('settings.shuffleError');}}

  let savingSimilar=false,similarError='';
  async function toggleSimilar(){
    if(savingSimilar)return;savingSimilar=true;similarError='';
    try{await saveContinueSimilar(!$continueSimilar);}
    catch{similarError=tr('settings.similarError');}
    finally{savingSimilar=false;}
  }

  let serverStatus='loading',serverVersion='',stats=null,statsError='',statsLoading=true;
  async function checkStatus(){serverStatus='loading';try{serverVersion=(await libApi('ping')).serverVersion||'?';serverStatus='ok';}catch{serverStatus='error';}}
  async function loadStats(){statsLoading=true;statsError='';try{stats=await getStats();}catch(e){statsError=e.message;}finally{statsLoading=false;}}
  const refreshAll=()=>Promise.all([checkStatus(),loadStats()]);

  // «Biblioteca escaneada» only when Navidrome confirmed it; a failure says why and offers Reintentar.
  let rescanMsg='',rescanOk=false,rescanLoading=false;
  async function rescan(){
    rescanLoading=true;rescanMsg='';
    try{({text:rescanMsg,ok:rescanOk}=rescanResult(await requestRescan()));}
    catch(e){rescanMsg=rescanFailure(e);rescanOk=false;}
    finally{rescanLoading=false;}
  }

  let logoutError='';
  async function doLogout(){
    if(!await sure(tr('settings.logoutConfirm',{app:APP_NAME}),tr('settings.logout')))return;
    closePlayer();logoutError='';
    try{await logout();setSession(null);location.reload();}
    catch{logoutError=tr('settings.logoutError');}
  }

  function bar(label,used,total){const pct=total>0?used/total*100:0;return {label,used,total,pct,warn:pct>85};}
  function fmtBytes(bytes){
    if(!bytes)return '0 B';
    const units=['B','KB','MB','GB','TB'];let i=0,v=bytes;
    while(v>=1024&&i<units.length-1){v/=1024;i++;}
    return `${v.toLocaleString(locale(),{minimumFractionDigits:i>1?1:0,maximumFractionDigits:i>1?1:0})} ${units[i]}`;
  }
  $: bars=stats?[bar($t('settings.disk'),stats.disk.used,stats.disk.total),bar($t('settings.ram'),stats.ram.used,stats.ram.total)]:[];
  // Requiem's administrator role (#21) shows «Cuentas»; the server checks it again on every operation.
  let admin=false,myName='';
  // The AppImage is only a file: the person decides whether it is also in the menu of applications.
  let inMenu=null,savingMenu=false,menuError='';
  async function toggleMenu(){
    savingMenu=true;menuError='';
    try{await desktop.menu.keep(!inMenu);inMenu=await desktop.menu.added();}
    catch{menuError=$t('settings.menuError');}
    finally{savingMenu=false;}
  }

  onMount(()=>{desktop?.menu.added().then(added=>inMenu=added).catch(()=>{});void refreshAll();me().then(r=>{admin=r.admin===true;myName=r.username;}).catch(()=>{});});
</script>

<section class="settings">
  <header>
    <img src="/requiem-192.png" alt="" class="logo" draggable="false">
    <h1>{$t('settings.title')}</h1>
    <button class="icon" aria-label={$t('common.refresh')} title={$t('common.refresh')} on:click={refreshAll}><i aria-hidden="true" class="ph ph-arrows-clockwise"></i></button>
  </header>

  <h2>{$t('settings.playback')}</h2>
  <div class="card">
    <SwitchRow title={$t('settings.similar')} hint={$t($continueSimilar?'settings.similarOn':'settings.similarOff')} on={$continueSimilar}
      disabled={savingSimilar} error={similarError} on:click={toggleSimilar} />
    <div class="choice">
      <b id="shuffle-label">{$t('settings.shuffle')}</b>
      <div class="segmented" role="radiogroup" aria-labelledby="shuffle-label">
        {#each [['classic',$t('settings.shuffleClassic')],['smart',$t('settings.shuffleSmart')]] as [value,label]}
          <button role="radio" aria-checked={$shuffleMode===value} class:on={$shuffleMode===value} on:click={()=>chooseShuffle(value)}>{label}</button>
        {/each}
      </div>
      <small>{$t($shuffleMode==='smart'?'settings.shuffleSmartHint':'settings.shuffleClassicHint')}</small>
      {#if shuffleError}<small class="error" role="alert">{shuffleError}</small>{/if}
    </div>
  </div>
  <BlocksPanel />

  <h2>{$t('settings.language')}</h2>
  <div class="card pad">
    <div class="segmented" role="radiogroup" aria-label={$t('settings.language')}>
      {#each [['system',$t('settings.languageSystem')],['es','Español'],['en','English']] as [value,label]}
        <button role="radio" aria-checked={$choice===value} class:on={$choice===value} on:click={()=>setLanguage(value)}>{label}</button>
      {/each}
    </div>
  </div>

  <h2>{$t('settings.server')}</h2>
  <div class="card pad">
    {#if !mobile}<p class="status"><span class="dot" class:ok={serverStatus==='ok'} class:bad={serverStatus==='error'}></span>
      <span><b>Navidrome</b><small>{serverStatus==='loading'?$t('settings.checking'):serverStatus==='ok'?$t('settings.connected',{version:serverVersion}):$t('settings.offline')}</small></span></p>{/if}
    {#if statsLoading}<p class="muted" role="status">{$t('common.loading')}</p>
    {:else if statsError}<p class="error" role="alert">{$t('settings.statsError',{error:statsError})}</p>
    {:else if stats}
      {#each bars as b}
        <div class="meter"><p><span>{b.label}</span><span>{$t('settings.of',{used:fmtBytes(b.used),total:fmtBytes(b.total)})}</span></p>
          <div class="track"><div class:warn={b.warn} style:width="{b.pct.toFixed(1)}%"></div></div></div>
      {/each}
      <div class="meter"><p><span>{$t('settings.cpu')}</span><span>{($t,stats.cpu_percent.toLocaleString(locale(),{minimumFractionDigits:1,maximumFractionDigits:1}))} %</span></p>
        <div class="track"><div class:warn={stats.cpu_percent>80} style:width="{Math.min(stats.cpu_percent,100).toFixed(1)}%"></div></div></div>
    {/if}
  </div>

  <h2>{$t('settings.search')}</h2>
  <div class="card pad">
    <p class="muted">{$t('settings.searchHint')}</p>
    <div class="segmented" role="radiogroup" aria-label={$t('settings.searchSource')}>
      {#each [['youtube_music','YouTube Music'],['youtube','YouTube']] as [value,label]}
        <button role="radio" aria-checked={source===value} class:on={source===value} on:click={()=>setSource(value)}>{label}</button>
      {/each}
    </div>
  </div>

  <h2>{$t('settings.library')}</h2>
  <div class="card pad">
    <p class="muted">{$t('settings.scanHint')}</p>
    <button class="primary" disabled={rescanLoading} on:click={rescan}>{#if rescanLoading}<i aria-hidden="true" class="ph ph-circle-notch spin"></i>{/if} {$t('settings.scan')}</button>
    {#if rescanMsg}<p class:ok={rescanOk} class:error={!rescanOk} role={rescanOk?'status':'alert'}>{rescanMsg}{#if !rescanOk}{' '}<button class="link" disabled={rescanLoading} on:click={rescan}>{$t('common.retry')}</button>{/if}</p>{/if}
  </div>

  {#if mobile}<DeviceSettings {fmtBytes} />{:else}
    <h2>{$t('device.saver')}</h2>
    <div class="card pad">
      <div class="segmented" role="group" aria-label={$t('device.saver')}>
        {#each [['no',$t('device.saverNo')],['datos',$t('device.saverData')],['siempre',$t('device.saverAlways')]] as [value,label]}
          <button class:on={$dataSaver===value} aria-pressed={$dataSaver===value} on:click={()=>setDataSaver(value)}>{label}</button>
        {/each}
      </div>
      <p class="muted">{$t('device.browserSaverHint')}</p>
      {#if $dataSaver==='datos'&&!knowsNetwork()}<p class="muted">{$t('device.browserUnknown')}</p>{/if}
    </div>
  {/if}
  {#if admin}<AccountsPanel me={myName} /><AudioCachePanel {fmtBytes} /><UpdatesPanel />{/if}
  {#if inMenu!==null}
    <h2>{$t('settings.computer')}</h2>
    <div class="card">
      <SwitchRow title={$t('settings.menu')} hint={$t(inMenu?'settings.menuOn':'settings.menuOff')} on={inMenu} disabled={savingMenu} error={menuError} on:click={toggleMenu} />
    </div>
  {/if}
  <h2>{$t('settings.account')}</h2>
  <div class="card pad">
    <p class="status"><i aria-hidden="true" class="ph-fill ph-user-circle user"></i><span><b>{session?.username??'—'}</b><small>{$t('settings.navidromeAccount')}</small></span></p>
    <button class="danger" on:click={doLogout}>{$t('settings.logout')}</button>
    {#if logoutError}<p class="error" role="alert">{logoutError}</p>{/if}
  </div>

  <footer>
    <img src="/requiem-192.png" alt="" draggable="false">
    <b>{APP_NAME}</b>
  </footer>
</section>

<style>
  .settings{max-width:760px;margin:0 auto;padding:1.25rem 1rem 8rem}
  header{display:flex;align-items:center;gap:.5rem;margin-bottom:.5rem}
  .logo{width:40px;height:40px;border-radius:10px}
  h1{font-size:2rem;font-weight:800;color:#fff;flex:1}
  h2{margin:1.5rem 0 .5rem .25rem;font-size:.78rem;letter-spacing:.08em;text-transform:uppercase;font-weight:700;color:var(--color-requiem-muted)}
  .card{background:#ffffff0a;border-radius:14px;overflow:hidden}
  .card.pad{padding:1rem;display:grid;gap:.85rem}
  .choice{display:grid;gap:.6rem;padding:.25rem 1rem 1rem}
  .status>span:not(.dot){flex:1;min-width:0;display:flex;flex-direction:column;gap:.15rem}
  b{font-weight:600;color:#fff}
  small,.muted{color:var(--color-requiem-muted);font-size:.85rem;line-height:1.35}
  .error{color:#ffb4a8;font-size:.85rem}
  .ok{color:#9be7c4;font-size:.85rem}
  .icon{width:44px;height:44px;display:grid;place-items:center;border-radius:50%;font-size:1.3rem;color:var(--color-requiem-muted)}
  .icon:hover{background:#ffffff14;color:#fff}
  .status{display:flex;align-items:center;gap:.75rem}
  .dot{width:10px;height:10px;border-radius:50%;background:#ffffff40;flex:none}
  .dot.ok{background:#2ec4b6}.dot.bad{background:#ff6b6b}
  .user{font-size:2.2rem;color:var(--color-requiem-accent)}
  .meter p{display:flex;justify-content:space-between;font-size:.88rem;margin-bottom:.35rem}
  .track{height:8px;border-radius:99px;background:#ffffff1a;overflow:hidden}
  .track div{height:100%;border-radius:99px;background:var(--color-requiem-accent)}
  .track div.warn{background:#ff8a80}
  .segmented{display:flex;background:#00000033;border-radius:99px;padding:3px}
  .segmented button{flex:1;padding:.55rem;border-radius:99px;font-size:.9rem;font-weight:600;color:var(--color-requiem-muted)}
  .segmented button.on{background:var(--color-requiem-accent);color:#16121d}
  .primary{display:flex;align-items:center;justify-content:center;gap:.5rem;padding:.7rem 1rem;border-radius:99px;background:var(--color-requiem-accent);color:#16121d;font-weight:700}
  .primary:disabled{opacity:.5}
  .danger{padding:.7rem 1rem;border-radius:99px;border:1px solid #ff8a8066;color:#ffb4a8;font-weight:600}
  .link{text-decoration:underline;text-align:left}
  form{display:grid;gap:.6rem}
  label{display:grid;gap:.3rem;font-size:.85rem;color:var(--color-requiem-muted)}
  input{background:#ffffff12;border-radius:8px;padding:.6rem .75rem;color:#fff}
  .spin{animation:spin 1s linear infinite}
  @keyframes spin{to{transform:rotate(360deg)}}
  footer{display:flex;flex-direction:column;align-items:center;gap:.25rem;margin-top:2rem;text-align:center}
  footer img{width:56px;height:56px;border-radius:14px;margin-bottom:.35rem}
  footer a{text-decoration:underline}
</style>

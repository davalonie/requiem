<script>
  import { desktop, mobile, mobileLogin } from './lib/native.js';
  import { desktopKeys } from './platform/desktop/app.js';
  import { adopt, t, tr } from './lib/i18n.js';
  import {SEARCH_SOURCE_KEY} from './lib/searchSource.js';
  import { onMount,tick } from 'svelte';
  import { getSession, setSession, me } from './lib/api.js';
  import { currentView, showView } from './lib/stores/viewStore.js';
  import { initAudio, loadPlaybackSettings, next, prev, togglePlayPause } from './lib/stores/playerStore.js';
  import { currentTrack,previewState } from './lib/stores/playerStore.js';

  import {expandedPlayerOpen,queuePanelOpen} from './lib/stores/uiStore.js';
  import {contextMenuState,closeContextMenu} from './lib/stores/contextMenuStore.js';
  import {saveSheet,startSaving} from './lib/saveSong.js';
  import {playlistPickerState,closePlaylistPicker} from './lib/stores/playlistPickerStore.js';
  function phoneBack(event){
    const dialog=[...document.querySelectorAll('dialog[open]')].at(-1);
    const pane=mainEl?.querySelector(':scope > div:not([hidden])');
    const back=pane?.querySelector('[data-phone-back], button[data-back]');
    if(dialog)dialog.close();
    else if($contextMenuState.visible)closeContextMenu();
    else if($saveSheet)saveSheet.set(null);
    else if($playlistPickerState.open)closePlaylistPicker();
    else if($queuePanelOpen)queuePanelOpen.set(false);
    else if($expandedPlayerOpen)expandedPlayerOpen.set(false);
    else if(back)back.click();
    else if($currentView!=='home')showView('home');
    else return;
    event.preventDefault();
  }

  import Login from './auth/Login.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import ServerAway from './components/ServerAway.svelte';
  import MobileNav from './components/MobileNav.svelte';
  import MiniPlayer from './components/MiniPlayer.svelte';
  import ExpandedPlayer from './components/ExpandedPlayer.svelte';
  import QueuePanel from './components/QueuePanel.svelte';
  import ContextMenu from './components/ContextMenu.svelte';
  import Toasts from './components/Toasts.svelte';
  import PhoneSnackbar from './components/PhoneSnackbar.svelte';
  import PlaylistPicker from './components/PlaylistPicker.svelte';
  import SaveSheet from './components/SaveSheet.svelte';
  import DownloadDialog from './components/DownloadDialog.svelte';
  import {askedDownload} from './lib/stores/downloadDialogStore.js';
  import {searchSource} from './lib/searchSource.js';
  import {keepShuffleMode} from './lib/shuffleMode.js';
  import {trackJob} from './lib/jobs.js';

  import Home from './views/Home.svelte';
  import Collection from './views/Collection.svelte';
  import UpdateNotice from './components/UpdateNotice.svelte';
  import AskDialog from './components/AskDialog.svelte';
  import ManualInbox from './views/ManualInbox.svelte';
  import Recover from './views/Recover.svelte';
  import PhoneImport from './views/PhoneImport.svelte';
  import ImportAll from './views/ImportAll.svelte';
  import {hasPendingLogin} from './lib/spotifyLogin.js';
  import More from './views/More.svelte';
  import Search from './views/Search.svelte';
  import Liked from './views/Liked.svelte';
  import Artists from './views/Artists.svelte';
  import Playlists from './views/Playlists.svelte';
  import Downloads from './views/Downloads.svelte';
  import Settings from './views/Settings.svelte';
  import MixedPlaylists from './views/MixedPlaylists.svelte';
  import Listening from './views/Listening.svelte';

  const VIEWS = {
    home: Home, more: More, search: Search, library: Collection, liked: Liked, artists: Artists,
    playlists: Playlists, jobs: Downloads, settings: Settings,
    mixed: MixedPlaylists, listening: Listening,
    ...(mobile?{'import-review':PhoneImport}:{}),
    'manual-inbox': ManualInbox, 'import-all': ImportAll, recover: Recover,
  };

  let mainEl, displayed=null;
  const scrollOffsets={};
  $: if(mainEl && displayed!==$currentView){
    if(displayed)scrollOffsets[displayed]=mainEl.scrollTop;
    displayed=$currentView;
    const view=displayed;tick().then(()=>{if(displayed===view)mainEl.scrollTop=scrollOffsets[view]||0;});
  }
  let visited=new Set();
  $: visited=new Set([...visited,$currentView]);
  let authed = false;
  let checking = true;
  let checkError = '';
  let loginNotice = '';
  let audioEl = desktop?.audio;
  let audioInitialized = false;

  async function checkSession() {
    checking=true;
    checkError='';
    // The phone's sign-in page: the native side opens the library once an account is in.
    if (mobileLogin && !desktop) { checking = false; return; }
    if (mobile) {
      try {
        const identity=await mobile.identity();
        setSession(identity);
        // Probe the stored session without delaying offline startup. A 401 reaches the native interceptor.
        void mobile.request({path:'/api/me',method:'GET'}).catch(()=>{});
        // Android keeps the interface language; it may have been changed in the phone's settings for the app.
        void mobile.language?.().then(adopt).catch(()=>{});
        localStorage.setItem(SEARCH_SOURCE_KEY,identity.searchSource);
        if(identity.shuffleMode)keepShuffleMode(identity.shuffleMode);
        authed = true;
      } catch { checkError = tr('app.deviceAccountError'); }
      checking = false;
      return;
    }
    // Back from Authentik: signed in, or the reason why not.
    const oidc = new URLSearchParams(location.search).get('oidc');
    const returning = oidc === 'done';
    if (oidc) history.replaceState(null, '', location.pathname);
    if (returning) setSession(null);
    if (oidc && !returning) loginNotice = oidc === 'denied' ? 'login.oidcDenied' : 'login.oidcFailed';
    const session = getSession();
    if (!session && !returning) { checking = false; return; }
    try {
      setSession(await me());
      authed = true;
    } catch (error) {
      if ([401,409].includes(error.status)) setSession(null);
      else checkError=tr('app.sessionError');
    }
    checking = false;
  }
  onMount(() => {
    const changed=e=>{if(e.key==='requiem.session')location.reload();};
    window.addEventListener('storage',changed);
    // Returning from Spotify's sign-in: that view finishes it and clears the address.
    if(hasPendingLogin()&&/[?&](code|error)=/.test(location.search))showView('import-all');
    // The Android app links here; the marker is dropped so a reload keeps whatever view is current.
    if(new URLSearchParams(location.search).get('abrir')==='importar-todo'){showView('import-all');history.replaceState(null,'',location.pathname);}
    if(mobile)window.addEventListener('requiem-back',phoneBack);
    void checkSession();
    const keys=desktop&&desktopKeys({toggle:togglePlayPause,next,prev,search:async()=>{showView('search');await tick();const field=document.querySelector('input[type="search"]');field?.focus();field?.select();},quit:desktop.quit});
    if(keys)window.addEventListener('keydown',keys);
    return ()=>{if(keys)window.removeEventListener('keydown',keys);window.removeEventListener('storage',changed);window.removeEventListener('requiem-back',phoneBack);};
  });

  // What was ticked in «Guardar en una playlist» and never reached the server, in this account.
  let stopSaving=null;
  $: if(authed&&!stopSaving)stopSaving=startSaving();
  $: if(!authed&&stopSaving){stopSaving();stopSaving=null;}
  function onLoginSuccess() { authed = true; loginNotice = ''; }

  $: if (authed && (mobile || audioEl) && !audioInitialized) {
    audioInitialized = true;
    initAudio(audioEl);
    void loadPlaybackSettings();
  }

  // Toggle body class so CSS can adjust view padding when player is visible
  $: if (typeof document !== 'undefined') {
    document.body.classList.toggle('player-visible', !!$currentTrack && (!mobile || !$previewState));
  }
</script>

{#if checking}
  <div class="fixed inset-0 bg-requiem-bg flex items-center justify-center">
    <img src="/requiem-192.png" alt="" class="w-12 h-12 rounded-xl animate-pulse" draggable="false">
  </div>
{:else if checkError}
  <section class="music-page"><p role="alert">{checkError}</p><button on:click={checkSession}>{$t('app.retryConnection')}</button></section>
{:else if !authed}
  <Login notice={loginNotice} on:success={onLoginSuccess} />
{:else}
  <div class="bg-requiem-bg text-requiem-text font-sans h-screen w-full overflow-hidden flex flex-col selection:bg-requiem-accent selection:text-white antialiased">
    <div class="flex-1 flex overflow-hidden">
      <Sidebar />
      <main bind:this={mainEl} class="flex-1 overflow-y-auto h-full md:pb-28 relative w-full" id="view">
        {#if desktop}<ServerAway />{/if}
        {#each Object.entries(VIEWS) as [view,component]}
          {#if visited.has(view)}<div hidden={$currentView!==view}><svelte:component this={component} /></div>{/if}
        {/each}
      </main>
    </div>

    <MobileNav />
    {#if !mobile || !$previewState}<MiniPlayer />{/if}
    <ExpandedPlayer />
    <QueuePanel />

    <ContextMenu />
    <PlaylistPicker />
    <SaveSheet />
    {#if $askedDownload}{#key $askedDownload}
      <DownloadDialog open={true} videoId={$askedDownload._musicTrack.source_id} artist={$askedDownload.artist} title={$askedDownload.title} album={$askedDownload.album||''}
        source={searchSource()} on:close={()=>askedDownload.set(null)} on:download={e=>trackJob(e.detail.jobId,e.detail.artist,e.detail.title)} />
    {/key}{/if}

    <UpdateNotice />
    <AskDialog />
    {#if mobile}<PhoneSnackbar />{:else}
    <div id="toast-container" class="fixed top-4 right-4 z-300 flex flex-col gap-2 pointer-events-none">
      <Toasts />
    </div>
    {/if}

    {#if !mobile && !desktop}<audio bind:this={audioEl} preload="metadata" id="audio"></audio>{/if}
  </div>
{/if}

<style>
  :global(body) { margin: 0; padding: 0; }
  :global(#app) { height: 100vh; overflow: hidden; }
</style>

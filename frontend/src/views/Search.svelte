<script>
  import {t,tr} from '../lib/i18n.js';
  import MaterialIcon from '../components/MaterialIcon.svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import {mobile} from '../lib/native.js';
  import {showView,searchFor,externalArtist} from '../lib/stores/viewStore.js';
  // Buscar: one field over the user's library (songs, albums, artists, playlists) and the permitted
  // external catalogue. Results are music rows with artwork; everything plays through the shared queue.
  import {onDestroy,onMount} from 'svelte';
  import {currentView} from '../lib/stores/viewStore.js';
  import {librarySongs,recentlyAdded} from '../lib/librarySongs.js';
  import {searchSource} from '../lib/searchSource.js';
  import {search as searchApi,library,coverArtUrl,getSession,artSize} from '../lib/api.js';
  import {playQueue,prepareTrack} from '../lib/stores/playerStore.js';
  import {externalSong} from '../lib/externalSongs.js';
  import {accountKey,api} from '../lib/homelab.js';
  import {loaders,context,count,albumEntry,playlistEntry,rowThumbs} from '../lib/lists.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import Shelf from '../components/Shelf.svelte';
  import Cover from '../components/Cover.svelte';
  import PlaylistDetail from '../components/PlaylistDetail.svelte';
  import LocalArtist from '../components/LocalArtist.svelte';
  import TrackList from '../components/TrackList.svelte';
  import PhoneAlbum from '../components/PhoneAlbum.svelte';
  import LibraryPlaylist from '../components/LibraryPlaylist.svelte';
  import {artistCards,matchingPlaylists} from '../lib/searchResults.js';
  import {pageScroll} from '../lib/pageScroll.js';
  import ArtistPage from '../components/ArtistPage.svelte';
  import AlbumPage from '../components/AlbumPage.svelte';

  const HISTORY_KEY=`requiem:search-history:${accountKey()}`;
  const FILTERS=[['todo','search.all'],['canciones','search.songs'],['artistas','search.artists'],['albumes','search.albums'],['playlists','search.playlists']];
  let resultSource='youtube_music';
  let query='',filter='todo',inputEl,timer=null,controller=null,run=0;
  let searched='',loading=false,error='',externalError=false;
  let local={songs:[],albums:[],artists:[]},external={songs:[],artists:[]},playlists=[];
  let ownPlaylists=null,ownLoadedAt=0;
  let stack=[];   // drill-down pages; the results stay underneath with their query and scroll
  const scrolled=pageScroll();
  $: void scrolled(stack.length);
  let history=readHistory();

  function readHistory(){try{return JSON.parse(localStorage.getItem(HISTORY_KEY)||'[]');}catch{return [];}}
  let historyWork=Promise.resolve();
  function syncHistory(action,query) {
    const run=async()=>{
      const result=await mobile.searchHistory({action,query});
      history=result.history;
    };
    historyWork=historyWork.then(run).catch(()=>showToast(tr('search.historyError'),'error'));
    return historyWork;
  }
  onMount(()=>{
    if(!mobile)return;
    const old=readHistory();
    historyWork=(async()=>{
      const result=await mobile.searchHistory({});
      history=result.history;
      if(!history.length && Array.isArray(old)) {
        for(const q of old.slice(0,20).reverse())if(typeof q==='string')history=(await mobile.searchHistory({action:'record',query:q})).history;
      }
      localStorage.removeItem(HISTORY_KEY);
    })().catch(()=>{});
  });
  function remember(q){if(mobile)return syncHistory('record',q);history=[q,...readHistory().filter(x=>x!==q)].slice(0,12);localStorage.setItem(HISTORY_KEY,JSON.stringify(history));}
  function forget(q){if(mobile)return syncHistory('remove',q);history=readHistory().filter(x=>x!==q);localStorage.setItem(HISTORY_KEY,JSON.stringify(history));}
  function clearHistory(){if(mobile)return syncHistory('clear');history=[];localStorage.removeItem(HISTORY_KEY);}

  const fold=s=>s.normalize('NFKD').replace(/[̀-ͯ]/g,'').toLowerCase();

  async function loadOwnPlaylists(signal){
    if(ownPlaylists&&Date.now()-ownLoadedAt<60000)return ownPlaylists;
    const [nativeLists,mixed]=await Promise.all([library('getPlaylists',{},{signal}),api.playlists().catch(()=>({playlists:[]}))]);
    const me=getSession()?.username;
    ownPlaylists=[...(nativeLists.playlists?.playlist||[]).filter(p=>!p.owner||p.owner===me).map(p=>({...p,kind:'local'})),
      ...mixed.playlists.map(p=>({...p,kind:'mixed'}))];
    ownLoadedAt=Date.now();
    return ownPlaylists;
  }

  // Typing schedules a search; a newer one aborts the requests of the previous and ignores late answers.
  function schedule(){
    clearTimeout(timer);
    const q=query.trim();
    if(q.length<(mobile?1:2)){cancel();searched='';error='';loading=false;return;}
    timer=setTimeout(()=>go(false),mobile?700:350);
  }
  function cancel(){run++;controller?.abort();controller=null;}
  // Another screen asked to search something (statistics → an artist).
  onMount(()=>searchFor.subscribe(text=>{if(!text)return;searchFor.set('');query=text;void go();}));
  onMount(()=>externalArtist.subscribe(id=>{
    if(!id)return;
    externalArtist.set('');
    stack=[{kind:'ytartist',id,returnTo:'listening'}];
  }));
  async function go(save=true){
    clearTimeout(timer);
    const q=query.trim();
    if(q.length<(mobile?1:2))return;
    if(save)remember(q);
    if(q===searched&&resultSource===searchSource()&&!error&&!externalError&&!loading&&!(mobile&&save&&q.length<3))return;
    cancel();
    const mine=run;controller=new AbortController();const signal=controller.signal;
    loading=true;error='';externalError=false;stack=[];
    searched=q;local={songs:localSongs(q),albums:[],artists:[]};external={songs:[],artists:[]};playlists=[];
    const source=searchSource();
    resultSource=source;
    const [lib,ext,artists]=await Promise.allSettled([
      library('search3',{query:q,songCount:12,albumCount:8,artistCount:6},{signal}).then(r=>{
        if(mine!==run)return;
        const found=r.searchResult3||{};
        local={songs:localSongs(q,found.song||[]),albums:found.album||[],artists:found.artist||[]};
      }),
      (!mobile||q.length>=3||save) && searchApi(q,15,source,signal,"songs").then(r=>{
        if(mine!==run)return;
        external={...external,songs:r.songs||[]};
        if(external.songs[0])prepareTrack(externalSong(external.songs[0]));
      }),
      (!mobile||q.length>=3||save) && source==="youtube_music" && searchApi(q,15,source,signal,"artists").then(r=>{
        if(mine===run)external={...external,artists:r.artists||[]};
      }),
      loadOwnPlaylists(signal).then(rows=>{
        if(mine===run)playlists=matchingPlaylists(rows,q);
      })]);
    if(mine!==run)return;
    loading=false;
    externalError=[ext,artists].some(r=>r.status==='rejected'&&r.reason?.status!==403);
    if(!local.songs.length&&lib.status==='rejected'&&ext.status==='rejected')error=lib.reason?.message||tr('search.failed');
  }
  onDestroy(()=>{clearTimeout(timer);cancel();});
  // «Añadidas recientemente»: the 20 newest songs of the library, as in the app. Read again each time Buscar opens.
  let recent=[],knownSongs=[];
  function localSongs(q,serverSongs=[]) {
    if(!mobile)return serverSongs;
    const term=fold(q);
    const matches=knownSongs.filter(s=>fold(s.title||'').includes(term)||fold(s.artist||'').includes(term));
    return [...new Map([...matches,...serverSongs].map(s=>[s.id,s])).values()];
  }
  async function loadRecent(refresh=false){
    try {knownSongs=await librarySongs(refresh?0:60000);}
    catch {if(mobile && !knownSongs.length)knownSongs=(await mobile.librarySongs({cached:true}).catch(()=>({songs:[]}))).songs;}
    recent=recentlyAdded(knownSongs);
    if(searched && mobile)local={...local,songs:localSongs(searched,local.songs)};
  }
  onMount(()=>currentView.subscribe(view=>{if(view==='search')void loadRecent();}));
  function playRecent(_,i){playQueue(recent.map(s=>({...s,_from:tr('search.recentlyAdded')})),i);}

  $: shown={
    songs:filter==='todo'||filter==='canciones',artists:filter==='todo'||filter==='artistas',
    albums:filter==='todo'||filter==='albumes',playlists:filter==='todo'||filter==='playlists'};
  $: limit=mobile?(filter==='todo'?5:undefined):(filter==='todo'?4:50);
  $: empty=searched&&!loading&&!error&&!(local.songs.length+local.albums.length+local.artists.length+external.songs.length+external.artists.length+playlists.length);
  $: emptyFilter=searched&&!loading&&!empty&&!error&&(
    (filter==='canciones'&&!local.songs.length&&!external.songs.length)||(filter==='artistas'&&!local.artists.length&&!external.artists.length)||
    (filter==='albumes'&&!local.albums.length)||(filter==='playlists'&&!playlists.length));

  // --- actions ---
  // Pressing a result plays that song alone: the ones around it only share a word with it.
  function playResult(song){playQueue([{...song,_from:tr('search.from',{query:searched})}]);}
  // A favourite, a rating or a deleted file changes the songs of the library this page keeps.
  async function libraryChanged(){
    await loadRecent(true);
    if(!knownSongs.length)return;
    const known=new Map(knownSongs.map(s=>[s.id,s]));
    local={...local,songs:local.songs.filter(s=>known.has(s.id)).map(s=>known.get(s.id))};
  }

  // --- drill-down ---
  let token=0;
  async function openList(entry){
    const mine=++token;
    // The phone opens the page Biblioteca opens, which reads its own songs.
    if(mobile){stack=[...stack,{kind:'list',entry}];return;}
    stack=[...stack,{kind:'list',entry,rows:[],loading:true,notice:''}];
    try{
      const data=await loaders[entry.type](entry);
      if(mine!==token)return;
      stack=stack.map(p=>p.entry===entry?{...p,rows:data.rows,loading:false,meta:count(data.rows.length)}:p);
    }catch(e){if(mine===token)stack=stack.map(p=>p.entry===entry?{...p,loading:false,notice:e.message}:p);}
  }
  // The same page as Biblioteca → Artistas: its songs and albums.
  function openLocalArtist(artist,external=null){stack=[...stack,{kind:'artist',artist,external}];}
  $: cards=artistCards(local.artists,external.artists,local.songs,external.songs);
  const back=()=>{const page=stack.at(-1);token++;stack=stack.slice(0,-1);if(page?.returnTo)showView(page.returnTo);};
</script>

{#if stack.length}
  {@const top=stack[stack.length-1]}
  {#if top.kind==='list'&&mobile}
    {#key top.entry.id}{#if top.entry.type==='album'}<PhoneAlbum id={top.entry.id} title={top.entry.title} on:back={back} />
    {:else}<LibraryPlaylist id={top.entry.id} title={top.entry.title} kind={top.entry.type} on:back={back}
      on:shared={e=>{ownPlaylists=null;stack=[...stack.slice(0,-1),{kind:'list',entry:{...top.entry,id:e.detail.id,title:e.detail.name,type:'mixed'}}];}} />{/if}{/key}
  {:else if top.kind==='list'}
    <PlaylistDetail title={top.entry.title} eyebrow={top.entry.eyebrow} description={top.entry.description||''} meta={top.meta||''}
      covers={top.entry.covers||[]} variant="plain" thumbs={rowThumbs(top.entry.type)} rows={top.rows} context={context(top.entry)} loading={top.loading} notice={top.notice}
      on:back={back}><div slot="empty"><p>{$t('home.listEmpty')}</p></div></PlaylistDetail>
  {:else}
    <div class={mobile?'':'search subpage'}>{#key top}
      {#if top.kind==='artist'}
        <LocalArtist id={top.artist.id} name={top.artist.name} external={top.external} on:back={back} on:album={e=>openList(albumEntry(e.detail))}
          on:external={e=>stack=[...stack,{kind:'ytartist',id:e.detail.channelId,name:e.detail.name}]} />
      {:else if top.kind==='ytartist'}
        <ArtistPage channelId={top.id} name={top.name||''} on:back={back} on:album={e=>stack=[...stack,{kind:'ytalbum',id:e.detail.browseId,title:e.detail.title}]} />
      {:else}<AlbumPage browseId={top.id} title={top.title} on:back={back} />{/if}
    {/key}</div>
  {/if}
{:else}
<div use:pullRefresh={()=>query.trim()?go(false):loadRecent(true)} class="search">
  {#if !mobile}<h1>{$t('search.title')}</h1>{/if}
  <div class="search-bar">
    {#if mobile}<button class="phone-back" data-phone-back aria-label={$t('search.back')} on:click={()=>{query='';schedule();showView('library');}}><i class="ph ph-arrow-left"></i></button>{/if}
  <form class="field" role="search" on:submit|preventDefault={()=>{inputEl?.blur();void go();}}>
    <MaterialIcon name="search" />
    <input bind:this={inputEl} bind:value={query} type="search" enterkeyhint="search" autocomplete="off" autocapitalize="off" spellcheck="false"
      aria-label={$t('search.field')} placeholder={$t('search.placeholder')} on:input={schedule}>
    {#if query}<button type="button" class="clear" aria-label={$t('search.clear')} on:click={()=>{query='';schedule();inputEl?.focus();}}><i aria-hidden="true" class="ph ph-x"></i></button>{/if}
  </form>
  </div>

  {#if searched||loading}
    <div class="chips" role="group" aria-label={$t('search.filter')}>
      {#each FILTERS as [id,label]}<button class="chip" class:on={filter===id} aria-pressed={filter===id} on:click={()=>filter=id}>{$t(label)}</button>{/each}
    </div>
  {/if}

  {#if loading&&!(local.songs.length+local.artists.length+local.albums.length+external.songs.length+external.artists.length+playlists.length)}
    <div class="state" role="status"><i aria-hidden="true" class="ph ph-circle-notch spin"></i><p>{$t('search.searching')}</p></div>
  {:else if error}
    <div class="state" role="alert"><i aria-hidden="true" class="ph ph-warning-circle"></i><p>{error}</p><button class="pill" on:click={()=>{searched='';void go();}}>{$t('common.retry')}</button></div>
  {:else if !searched}
    {#if history.length||recent.length}
    {#if history.length}
      <section>
        <header class="section-head"><h2>{$t('search.recent')}</h2><button class="link" on:click={clearHistory}>{$t('search.clearAll')}</button></header>
        <ul class="rows">{#each history as h (h)}
          <li class="history"><button class="row" on:click={()=>{query=h;void go();}}><span class="art round"><i aria-hidden="true" class="ph ph-clock-counter-clockwise"></i></span><span class="text"><b>{h}</b></span></button>
            <button class="icon" aria-label={$t('search.forget',{query:h})} on:click={()=>forget(h)}><i aria-hidden="true" class="ph ph-x"></i></button></li>
        {/each}</ul>
      </section>
    {/if}
    {#if recent.length}
      <section>
        <header class="section-head"><h2>{$t('search.recentlyAdded')}</h2></header>
        <TrackList songs={recent} tools={false} heart={!mobile} onPlay={playRecent} onRefresh={libraryChanged} />
      </section>
    {/if}
    {:else}
      <div class="state"><i aria-hidden="true" class="ph ph-magnifying-glass"></i><p>{$t('search.hint')}</p></div>
    {/if}
  {:else if empty}
    <div class="state"><i aria-hidden="true" class="ph ph-magnifying-glass"></i><p>{$t('search.none',{query:searched})}</p></div>
  {:else}
    <div class:stale={loading} aria-busy={loading}>
    {#if emptyFilter}<div class="state"><p>{$t('search.noneOf',{what:$t(FILTERS.find(f=>f[0]===filter)[1]).toLowerCase(),query:searched})}</p></div>{/if}

    {#if shown.songs&&local.songs.length}
      <section><h2>{$t('search.inLibrary')}</h2>
        <TrackList songs={local.songs.slice(0,limit)} tools={false} heart={!mobile} onPlay={playResult} onRefresh={libraryChanged} />
      </section>
    {/if}

    {#if shown.artists&&cards.length}
      <section class="artists"><h2>{$t('search.artists')}</h2>
        <Shelf name={$t('search.artists')}>
          {#each cards as c (c.key)}
            {@const art=c.local?.coverArt?[coverArtUrl(c.local.coverArt,200)]:c.external?.thumbnail?[c.external.thumbnail]:[]}
            <button class="artist" aria-label={$t('home.open',{name:c.name})} on:click={()=>c.local?openLocalArtist(c.local,c.external):stack=[...stack,{kind:'ytartist',id:c.external.channelId,name:c.name}]}>
              <Cover covers={art} variant="artist" size={200} /><b>{c.name}</b><small>{$t(c.local&&c.external?'search.bothSources':c.local?'search.libraryOnly':'search.artist')}</small></button>
          {/each}
        </Shelf>
      </section>
    {/if}

    {#if shown.albums&&local.albums.length}
      <section><h2>{$t('search.albums')}</h2>
        <ul class="rows">{#each local.albums.slice(0,limit) as a (a.id)}
          <li><button class="row" aria-label={$t('home.open',{name:a.name})} on:click={()=>openList(albumEntry(a))}>
            <span class="art"><Cover covers={a.coverArt?[coverArtUrl(a.coverArt,artSize(48,96,300))]:[]} size={96} /></span>
            <span class="text"><b>{a.name}</b><small>{$t('search.albumOf',{artist:a.artist})}</small></span><i aria-hidden="true" class="ph ph-caret-right chevron"></i></button></li>
        {/each}</ul>
      </section>
    {/if}

    {#if shown.playlists&&playlists.length}
      <section><h2>{$t('search.playlists')}</h2>
        <ul class="rows">{#each playlists.slice(0,limit) as p (p.kind+p.id)}
          {@const entry=playlistEntry(p)}
          <li><button class="row" aria-label={$t('home.open',{name:p.name})} on:click={()=>openList(entry)}>
            <span class="art"><Cover covers={entry.covers} size={96} /></span>
            <span class="text"><b>{p.name}</b><small>Playlist{entry.songs!=null?` · ${count(entry.songs)}`:''}</small></span><i aria-hidden="true" class="ph ph-caret-right chevron"></i></button></li>
        {/each}</ul>
      </section>
    {/if}

    {#if shown.songs&&external.songs.length}
      <section><h2>{$t(local.songs.length?'search.moreSongs':'search.songs')}</h2>
        <TrackList songs={external.songs.slice(0,filter==='todo'?8:50).map(row=>externalSong(row))} tools={false} heart={false} onPlay={playResult} />
      </section>
    {:else if shown.songs&&externalError}
      <p class="hint" role="status">{$t('search.externalDown')}</p>
    {/if}
    </div>
  {/if}
</div>
{/if}

<style>
  .search-bar{display:contents}
  .search{width:100%;max-width:1100px;margin:0 auto;padding:16px 16px 32px}
  @media(min-width:768px){.search{padding:28px 32px 40px}}
  h1{font-size:1.9rem;font-weight:800;margin:4px 0 14px}
  h2{font-size:1.2rem;font-weight:700;margin:0 0 6px}
  section{margin-top:26px}
  .section-head{display:flex;align-items:center;justify-content:space-between}
  .link{color:var(--color-requiem-muted);font-size:.85rem;padding:8px}
  .link:hover{color:#fff}
  .field{position:sticky;top:0;z-index:5;display:flex;align-items:center;gap:10px;background:#fff;color:#121015;border-radius:10px;padding:0 14px;height:52px;box-shadow:0 0 0 12px var(--color-requiem-bg)}
  .field:focus-within{outline:3px solid var(--color-requiem-accent);outline-offset:1px}
  .field>i{font-size:1.4rem}
  .field input{flex:1;min-width:0;height:100%;background:transparent;border:0;outline:0;font-size:1.05rem;font-weight:600;color:#121015}
  .field input::placeholder{color:#4a4553}
  .field input::-webkit-search-cancel-button{display:none}
  .clear{width:36px;height:36px;display:grid;place-items:center;border-radius:50%;color:#121015}
  .clear:hover{background:#0001}
  .chips{display:flex;gap:8px;overflow-x:auto;padding:18px 0 2px;scrollbar-width:none}
  .chip{flex-shrink:0;padding:8px 16px;border-radius:999px;background:#ffffff14;font-size:.9rem;font-weight:500}
  .chip.on{background:var(--color-requiem-accent);color:#121015;font-weight:700}
  .rows{list-style:none;margin:0;padding:0}
  .rows li{position:relative;display:flex;align-items:center;border-radius:8px}
  .row{flex:1;min-width:0;display:flex;align-items:center;gap:12px;padding:7px 8px;border-radius:8px;text-align:left}
  .row:hover,.row:focus-visible{background:#ffffff0d}
  .art{position:relative;width:52px;height:52px;flex-shrink:0;display:block}
  .art.round{display:grid;place-items:center;border-radius:50%;background:#ffffff14;font-size:1.3rem;color:var(--color-requiem-muted)}
  .text{flex:1;min-width:0;display:flex;flex-direction:column}
  .text b{font-weight:500;font-size:1rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .text small{color:var(--color-requiem-muted);font-size:.85rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
  .chevron{color:var(--color-requiem-muted)}
  .icon{width:44px;height:44px;flex-shrink:0;display:grid;place-items:center;border-radius:50%;color:var(--color-requiem-muted);font-size:1.3rem}
  .icon:hover{color:#fff;background:#ffffff14}
  .artists{--column:112px;--middle:56px;padding-top:6px}
  .artist{display:flex;flex-direction:column;align-items:center;gap:6px;padding:6px;border-radius:10px;text-align:center}
  .artist:hover{background:#ffffff0d}
  .artist b{font-size:.9rem;font-weight:600;max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
  .artist small{font-size:.75rem;color:var(--color-requiem-muted)}
  @media(min-width:768px){.artists{--column:148px;--middle:74px}}
  .state{display:flex;flex-direction:column;align-items:center;gap:12px;padding:56px 16px;text-align:center;color:var(--color-requiem-muted)}
  .state i{font-size:2.6rem}
  .state p{max-width:34ch}
  .spin{animation:spin 1s linear infinite}
  @keyframes spin{to{transform:rotate(360deg)}}
  .stale{opacity:.55;transition:opacity .2s}
  .hint{color:var(--color-requiem-muted);font-size:.9rem;margin-top:16px}
  .pill{padding:10px 20px;border-radius:999px;background:var(--color-requiem-accent);color:#121015;font-weight:700}
  .subpage{padding-top:12px}
  .back{width:40px;height:40px;display:grid;place-items:center;border-radius:50%;background:#ffffff14;font-size:1.2rem;margin-bottom:12px}
  .eyebrow{font-size:.75rem;letter-spacing:.08em;text-transform:uppercase;color:var(--color-requiem-muted);font-weight:600}
  .history .row{padding:9px 8px}
</style>

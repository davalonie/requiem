<script>
  import {t,tr} from '../lib/i18n.js';
  import {onMount} from 'svelte';
  import {getSession} from '../lib/api.js';
  import {currentView,showView} from '../lib/stores/viewStore.js';
  import {beginLogin,completeLogin,readLibrary,redirectUri} from '../lib/spotifyLogin.js';
  import {loadBatch,batchStatus,loadConfig,saveConfig,startBatch,resumeBatch,pauseBatch,removeFromBatch,forgetBatch,proposeFromSpotify,
    proposeFromArchive,validateArchive,batchError,noteLabel,importable,playlistProgress,pauseReason} from '../lib/importBatch.js';

  let batch=null, loading=true, busy='', error='', reading='', unreadable=[], spotifyUser='';
  let clientId='', fixed=false, editingId=false, draftId='';
  let chosen={}, names={}, alive=true, timer=null, epoch=0;

  $: selected=batch?.status==='preview'?batch.playlists.filter(p=>chosen[p.index]&&importable(p)):[];
  $: songs=selected.reduce((sum,p)=>sum+p.total,0);
  $: finished=batch?.playlists.filter(p=>p.import&&p.import.status!=='running'&&p.state!=='waiting').length||0;
  $: queued=batch?.playlists.filter(p=>p.state!=='skipped').length||0;
  $: review=batch?.playlists.reduce((sum,p)=>sum+(p.import?.review||0),0)||0;

  function show(next) {
    batch=next;
    if(next?.status==='preview'){
      chosen=Object.fromEntries(next.playlists.map(p=>[p.index,importable(p)&&!p.existing]));
      names=Object.fromEntries(next.playlists.map(p=>[p.index,p.name]));
    }
    schedule();
  }
  function schedule() {
    clearTimeout(timer);
    if(!alive||batch?.status!=='running')return;
    const mine=epoch, session=getSession();
    timer=setTimeout(async()=>{
      try{const next=await batchStatus(batch.id);if(alive&&mine===epoch&&getSession()===session)batch=next;}
      catch(e){if(e.status===404&&mine===epoch)batch=null;}
      if(mine===epoch)schedule();
    },3000);
  }
  async function run(label,work) {
    if(busy)return;
    busy=label;error='';epoch++;clearTimeout(timer);
    try{await work();}catch(e){if(alive)error=batchError(e);}
    finally{busy='';schedule();}
  }

  async function open() {
    loading=true;error='';
    const session=getSession();
    try {
      const config=await loadConfig();
      if(!alive||getSession()!==session)return;
      clientId=config.spotifyClientId||'';fixed=!!config.fixed;draftId=clientId;
      let token=null;
      try{token=await completeLogin();}
      catch(e){error=e.message;}
      // The one-time code must not stay in the address bar, the history or a reload.
      if(/[?&](code|error)=/.test(location.search))history.replaceState(null,'',location.pathname);
      if(token){await fromSpotify(token);return;}
      show((await loadBatch()).batch);
    } catch(e){if(alive)error=batchError(e);}
    finally{if(alive){loading=false;reading='';}}
  }
  async function fromSpotify(token) {
    reading=tr('all.readingLibrary');
    const library=await readLibrary(token,{onProgress:name=>{if(alive)reading=tr('all.readingList',{name});}});
    if(!alive)return;
    spotifyUser=library.user;unreadable=library.unreadable;
    if(!library.playlists.length){error=tr('all.nothing');show((await loadBatch()).batch);return;}
    reading=tr('all.preparing');
    show(await proposeFromSpotify(library.playlists));
  }
  onMount(()=>{
    alive=true;
    const unsubscribe=currentView.subscribe(view=>{if(view==='import-all')void open();else clearTimeout(timer);});
    return ()=>{alive=false;epoch++;clearTimeout(timer);unsubscribe();};
  });

  const connect=()=>run('spotify',async()=>{location.assign(await beginLogin(clientId));});
  const keepId=()=>run('config',async()=>{const saved=await saveConfig(draftId.trim());clientId=saved.spotifyClientId;editingId=false;});
  function pickArchive(event) {
    const file=event.target.files?.[0];event.target.value='';
    if(!file)return;
    try{validateArchive(file);}catch(e){error=e.message;return;}
    unreadable=[];spotifyUser='';
    void run('zip',async()=>show(await proposeFromArchive(file)));
  }
  const begin=()=>run('start',async()=>show(await startBatch(batch.id,selected.map(p=>p.index),
    Object.fromEntries(selected.filter(p=>names[p.index]?.trim()&&names[p.index].trim()!==p.name).map(p=>[p.index,names[p.index].trim()])))));
  const resume=()=>run('resume',async()=>show(await resumeBatch(batch.id)));
  const pause=()=>run('pause',async()=>show(await pauseBatch(batch.id)));
  const drop=p=>run('remove',async()=>show(await removeFromBatch(batch.id,p.index)));
  const discard=()=>run('forget',async()=>{await forgetBatch(batch.id);unreadable=[];show(null);});
  function all(value){chosen=Object.fromEntries(batch.playlists.map(p=>[p.index,value&&importable(p)]));}
</script>

<section class="import-all music-page">
  <button class="back" on:click={()=>showView('library')}>{$t('all.back')}</button>
  <h1>{$t('all.title')}</h1>
  {#if error}<p role="alert">{error}</p>{/if}

  {#if loading||reading}
    <p role="status" class="status">{reading||$t('all.loading')}</p>
  {:else if !batch}
    <p class="intro">{$t('all.intro')}</p>
    <div class="sources">
      <article>
        <h2>{$t('all.fileTitle')}</h2>
        <p>{$t('all.fileHint')}</p>
        <ol>
          <li>{#each $t('all.step1').split('{exportify}') as part,k}{part}{#if k===0}<a href="https://github.com/watsonbox/exportify" target="_blank" rel="noopener noreferrer">Exportify</a>{/if}{/each}</li>
          <li>{$t('all.step2')}</li>
          <li>{$t('all.step3')}</li>
        </ol>
        <label class="file">{$t('all.zip')}<input type="file" accept=".zip,application/zip" disabled={!!busy} on:change={pickArchive} /></label>
        {#if busy==='zip'}<p role="status">{$t('all.readingFile')}</p>{/if}
      </article>
      <article>
        <h2>{$t('all.loginTitle')}</h2>
        <p>{$t('all.loginHint')}</p>
        {#if clientId&&!editingId}
          <button class="primary" disabled={!!busy} on:click={connect}>{$t('all.connect')}</button>
          {#if !fixed}<button class="link" on:click={()=>{editingId=true;draftId=clientId;}}>{$t('all.changeId')}</button>{/if}
          <p class="hint">{$t('all.loginPrivacy')}</p>
        {:else}
          <label class="field">{$t('all.clientId')}
            <input bind:value={draftId} autocomplete="off" spellcheck="false" placeholder={$t('all.clientIdPlaceholder')} /></label>
          <p class="hint">{#each $t('all.clientIdHint').split('{uri}') as part,k}{part}{#if k===0}<code>{redirectUri()}</code>{/if}{/each}</p>
          <button class="primary" disabled={!!busy||!/^[0-9a-f]{32}$/.test(draftId.trim())} on:click={keepId}>{$t('common.save')}</button>
          {#if clientId}<button class="link" on:click={()=>editingId=false}>{$t('common.cancel')}</button>{/if}
        {/if}
      </article>
    </div>
  {:else if batch.status==='preview'}
    <p class="intro">{batch.source==='spotify'?(spotifyUser?$t('all.fromSpotifyUser',{user:spotifyUser}):$t('all.fromSpotify')):$t('all.fromFile')} {$t('all.choose')}</p>
    <div class="bar"><button on:click={()=>all(true)}>{$t('all.markAll')}</button><button on:click={()=>all(false)}>{$t('all.markNone')}</button></div>
    <ul class="rows">
      {#each batch.playlists as p (p.index)}
        <li class:off={!importable(p)}>
          <input type="checkbox" aria-label={$t('all.importOne',{name:p.name})} bind:checked={chosen[p.index]} disabled={!importable(p)||!!busy} />
          <input class="name" aria-label={$t('all.nameFor',{name:p.name})} bind:value={names[p.index]} maxlength="150" disabled={!importable(p)||!!busy} />
          <span class="count">{$t('common.songs',{count:p.total})}</span>
          <span class="note">{[noteLabel(p.note),p.existing?$t('all.existing'):''].filter(Boolean).join(' · ')}</span>
        </li>
      {/each}
    </ul>
    {#if unreadable.length}
      <details class="unreadable"><summary>{$t('all.unreadable',{count:unreadable.length})}</summary>
        <p>{$t('all.unreadableHint')}</p>
        <ul>{#each unreadable as u}<li>{u.name}{u.owner?` · ${u.owner}`:''}{u.total!=null?` · ${$t('common.songs',{count:u.total})}`:''}</li>{/each}</ul>
      </details>
    {/if}
    <div class="actions">
      <button class="primary" disabled={!!busy||!selected.length} on:click={begin}>{$t('all.begin',{count:selected.length,songs:$t('common.songs',{count:songs})})}</button>
      <button disabled={!!busy} on:click={discard}>{$t('all.discard')}</button>
    </div>
    <p class="hint">{$t('all.oneByOne')}</p>
  {:else}
    <p class="status" role="status">
      {#if batch.status==='running'}{$t('all.running',{finished,queued})}
      {:else if batch.status==='paused'}{pauseReason(batch.reason)}
      {:else}{review?$t('all.doneReview',{finished,queued,review}):$t('all.done',{finished,queued})}{/if}
    </p>
    <ul class="rows progress">
      {#each batch.playlists.filter(p=>p.state!=='skipped') as p (p.index)}
        {@const state=playlistProgress(p)}
        <li><span class="title">{p.name}</span><span class="count">{$t('common.songs',{count:p.total})}</span><span class={`note ${state.tone}`}>{state.label}</span>
          {#if p.state==='waiting'}<button class="link drop" disabled={!!busy} on:click={()=>drop(p)} aria-label={$t('all.dropFrom',{name:p.name})}>{$t('all.drop')}</button>{/if}</li>
      {/each}
    </ul>
    <div class="actions">
      {#if batch.status==='running'}<button disabled={!!busy} on:click={pause}>{$t('all.pause')}</button>{/if}
      {#if batch.status==='paused'}<button class="primary" disabled={!!busy} on:click={resume}>{$t('all.resume')}</button>{/if}
      <button on:click={()=>showView('library')}>{$t('all.review')}</button>
      {#if batch.status!=='running'}<button disabled={!!busy} on:click={discard}>{$t(batch.status==='done'?'all.again':'all.forget')}</button>{/if}
    </div>
    {#if batch.status!=='done'}<p class="hint">{$t('all.reviewHint')}</p>{/if}
  {/if}
</section>

<style>
  .import-all{max-width:1000px;margin:0 auto;padding:20px 16px 40px}.back{margin-bottom:14px;color:var(--color-requiem-muted)}
  h1{font-size:1.8rem;font-weight:750;margin-bottom:10px}h2{font-size:1.1rem;font-weight:650;margin-bottom:8px}
  .intro,.hint,.sources p{color:var(--color-requiem-muted);max-width:75ch}.hint{font-size:.85rem;margin-top:10px}.status{margin:14px 0;font-weight:600}
  .sources{display:grid;gap:14px;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));margin-top:18px}
  article{padding:18px;background:#ffffff08;border:1px solid #ffffff1a;border-radius:14px;min-width:0}
  ol{margin:10px 0 12px 20px;list-style:decimal;color:var(--color-requiem-muted)}a{color:var(--color-requiem-accent);text-decoration:underline}
  .file,.field{display:flex;flex-direction:column;gap:8px;margin:12px 0;font-size:.9rem}.file input{max-width:100%;min-width:0}
  .field input,.name{background:#ffffff0d;padding:9px 11px;border-radius:9px;border:1px solid #ffffff30;color:inherit;min-width:0}
  code{overflow-wrap:anywhere;background:#ffffff14;padding:1px 5px;border-radius:5px}
  button{border:1px solid #ffffff35;padding:9px 13px;border-radius:9px}button.primary{background:var(--color-requiem-accent);color:#121015;font-weight:650;border-color:transparent}
  button.link{border:0;color:var(--color-requiem-muted);text-decoration:underline}button:disabled{opacity:.45}
  .bar,.actions{display:flex;gap:8px;flex-wrap:wrap;margin:14px 0}
  .rows{display:grid;gap:6px}.rows li{display:grid;grid-template-columns:auto minmax(0,1fr) auto;gap:6px 12px;align-items:center;padding:10px 12px;background:#ffffff08;border:1px solid #ffffff14;border-radius:11px}
  .rows.progress li{grid-template-columns:minmax(0,1fr) auto}.rows li.off{opacity:.55}.title{overflow-wrap:anywhere;font-weight:600;min-width:0}.drop{grid-column:1/-1;justify-self:start;padding:0}
  .count{color:var(--color-requiem-muted);font-size:.85rem;white-space:nowrap}.note{grid-column:1/-1;font-size:.85rem;color:var(--color-requiem-muted)}.note:empty{display:none}
  .note.active{color:var(--color-requiem-accent)}.note.done{color:var(--color-requiem-success,#86efac)}.note.review{color:#fcd34d}.note.error{color:#fca5a5}
  .unreadable{margin:14px 0;color:var(--color-requiem-muted)}.unreadable ul{margin:8px 0 0 18px;list-style:disc}
  [role=alert]{color:#fca5a5;margin:10px 0}
</style>

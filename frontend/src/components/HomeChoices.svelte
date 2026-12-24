<script>
  // «Personalizar Inicio» and the optional welcome of a new account: artists, genres, how adventurous the daily
  // mix is, whether requests may leave the server, and which lists Inicio shows. Nothing here downloads music.
  import {createEventDispatcher} from 'svelte';
  import {t,tr} from '../lib/i18n.js';
  import {searchArtists} from '../lib/api.js';
  import {api} from '../lib/homelab.js';
  import {MAX_ARTISTS,PROFILES,changes} from '../lib/home.js';
  import {showView} from '../lib/stores/viewStore.js';
  import {showToast} from '../lib/stores/toastStore.js';

  /** As the server answers `/api/home/welcome`. */
  export let answers;
  /** `[{key, visible}]`; none in the welcome. */
  export let lists=[];
  export let welcome=false;
  const dispatch=createEventDispatcher();

  let artists=[...answers.artists],genres=[...answers.genres],profile=answers.profile,external=answers.external;
  let visible=lists.map(l=>({...l}));
  let query='',found=[],searching=false,failed=false,saving=false,timer=null,turn=0;

  function search(){
    clearTimeout(timer);const mine=++turn;failed=false;
    const text=query.trim();
    if(text.length<2){found=[];searching=false;return;}
    searching=true;
    timer=setTimeout(async()=>{
      try{
        const result=await searchArtists(text,6);
        if(mine===turn)found=(Array.isArray(result)?result:result.artists||[]).filter(a=>a.channelId&&a.name);
      }catch{if(mine===turn){found=[];failed=true;}}
      finally{if(mine===turn)searching=false;}
    },350);
  }
  const chosen=(list,id)=>list.some(a=>a.channelId===id);
  function toggleArtist(a){
    if(chosen(artists,a.channelId))artists=artists.filter(x=>x.channelId!==a.channelId);
    else if(artists.length<MAX_ARTISTS){artists=[...artists,{name:a.name,channelId:a.channelId}];query='';found=[];turn++;searching=false;}
  }
  const toggleGenre=slug=>genres=genres.includes(slug)?genres.filter(g=>g!==slug):[...genres,slug];

  async function save(){
    if(saving)return;saving=true;
    try{
      const changed=changes(answers,{artists,genres,profile,external});
      if(changed||welcome)await api.saveWelcome(changed||{});
      if(visible.some((l,i)=>l.visible!==lists[i].visible))await api.saveHomeLists(visible.filter(l=>!l.visible).map(l=>l.key));
      showToast(tr(welcome?'choices.started':'choices.saved'));
      dispatch('done');
    }catch(e){showToast(e.message,'error');}
    finally{saving=false;}
  }
</script>

<section class="choices">
  <header>
    <button class="back" data-back aria-label={$t('common.back')} on:click={()=>dispatch('back')}><i aria-hidden="true" class="ph ph-arrow-left"></i></button>
    <h1>{$t(welcome?'choices.welcomeTitle':'choices.title')}</h1>
  </header>
  <p class="muted">{$t(welcome?'choices.welcomeIntro':'choices.intro')}</p>

  <h2 id="choices-artists">{$t('choices.artists')}</h2>
  <div class="card pad">
    <p class="muted">{$t('choices.artistsHint',{max:MAX_ARTISTS})}</p>
    {#if artists.length}
      <ul class="chips">
        {#each artists as a (a.channelId)}
          <li><button class="chip on" on:click={()=>toggleArtist(a)} aria-label={$t('choices.removeArtist',{name:a.name})}>{a.name} <i aria-hidden="true" class="ph-bold ph-x"></i></button></li>
        {/each}
      </ul>
    {/if}
    {#if artists.length<MAX_ARTISTS}
      <input type="search" autocomplete="off" enterkeyhint="search" placeholder={$t('choices.searchArtist')} aria-labelledby="choices-artists" bind:value={query} on:input={search}>
      {#if searching}<p class="muted" role="status">{$t('common.loading')}</p>
      {:else if failed}<p class="error" role="alert">{$t('choices.searchError')}</p>
      {:else if query.trim().length>1&&!found.length}<p class="muted" role="status">{$t('choices.nobody')}</p>{/if}
      {#if found.length}
        <ul class="found">
          {#each found as a (a.channelId)}
            <li><button on:click={()=>toggleArtist(a)} aria-pressed={chosen(artists,a.channelId)}>
              {#if a.thumbnail}<img src={a.thumbnail} alt="" loading="lazy" referrerpolicy="no-referrer">{:else}<span class="blank" aria-hidden="true"></span>{/if}
              <b>{a.name}</b><i aria-hidden="true" class={chosen(artists,a.channelId)?'ph-bold ph-check':'ph ph-plus'}></i></button></li>
          {/each}
        </ul>
      {/if}
    {/if}
  </div>

  <h2>{$t('choices.genres')}</h2>
  <ul class="chips">
    {#each answers.available as slug (slug)}
      <li><button class="chip" class:on={genres.includes(slug)} aria-pressed={genres.includes(slug)} on:click={()=>toggleGenre(slug)}>{$t(`genre.${slug}`)}</button></li>
    {/each}
  </ul>

  <h2 id="choices-profile">{$t('choices.profile')}</h2>
  <div class="card pad">
    <div class="segmented" role="radiogroup" aria-labelledby="choices-profile">
      {#each PROFILES as value (value)}
        <button role="radio" aria-checked={profile===value} class:on={profile===value} on:click={()=>profile=value}>{$t(`choices.${value}`)}</button>
      {/each}
    </div>
    <p class="muted">{$t(`choices.${profile}Text`)}</p>
  </div>

  {#if answers.externalAvailable}
    <h2>{$t('choices.sources')}</h2>
    <div class="card">
      <button class="row" role="switch" aria-checked={external} on:click={()=>external=!external}>
        <span><b>{$t('choices.external')}</b><small>{$t(external?'choices.externalOn':'choices.externalOff')}</small></span>
        <span class="switch" class:on={external} aria-hidden="true"><span></span></span>
      </button>
    </div>
  {/if}

  {#if visible.length}
    <h2>{$t('choices.lists')}</h2>
    <div class="card">
      {#each visible as l (l.key)}
        <button class="row" role="switch" aria-checked={l.visible} on:click={()=>visible=visible.map(x=>x===l?{...x,visible:!x.visible}:x)}>
          <span><b>{$t(`choices.list.${l.key}`)}</b><small>{$t(`choices.listText.${l.key}`)}</small></span>
          <span class="switch" class:on={l.visible} aria-hidden="true"><span></span></span>
        </button>
      {/each}
    </div>
  {/if}

  {#if welcome}
    <h2>{$t('choices.import')}</h2>
    <div class="card pad">
      <p class="muted">{$t('choices.importHint')}</p>
      <button class="secondary" on:click={()=>showView('import-all')}>{$t('choices.importButton')}</button>
    </div>
  {/if}

  <div class="actions">
    {#if welcome}<button class="secondary" disabled={saving} on:click={()=>dispatch('skip')}>{$t('choices.skip')}</button>{/if}
    <button class="primary" disabled={saving} on:click={save}>{$t(welcome?'choices.start':'common.save')}</button>
  </div>
</section>

<style>
  .choices{padding:16px 16px 32px;max-width:720px;margin:0 auto;display:grid;gap:.75rem}
  header{display:flex;align-items:center;gap:.6rem}
  .back{width:44px;height:44px;margin-left:-10px;display:grid;place-items:center;border-radius:50%;font-size:1.35rem}
  h1{font-size:1.4rem;font-weight:800;letter-spacing:-.01em}
  h2{margin-top:.9rem;font-size:1.05rem;font-weight:700}
  .muted{color:var(--color-requiem-muted);font-size:.88rem;line-height:1.45}
  .error{color:#ff9c9c;font-size:.88rem}
  .card{background:#ffffff0a;border-radius:14px;overflow:hidden}
  .card.pad{padding:1rem;display:grid;gap:.85rem}
  .chips{display:flex;flex-wrap:wrap;gap:.5rem}
  .chip{min-height:40px;padding:.45rem .95rem;border-radius:99px;background:#ffffff14;font-size:.9rem;font-weight:600;overflow-wrap:anywhere;text-align:left}
  .chip.on{background:var(--color-requiem-accent);color:#16121d}
  .chip i{font-size:.75rem}
  input{width:100%;padding:.75rem 1rem;border-radius:10px;background:#00000040;font-size:1rem}
  .found button{display:flex;align-items:center;gap:.8rem;width:100%;min-height:56px;text-align:left}
  .found img,.blank{flex:none;width:42px;height:42px;border-radius:50%;object-fit:cover;background:#ffffff14}
  .found b{flex:1;min-width:0;font-weight:600;overflow-wrap:anywhere}
  .segmented{display:flex;background:#00000033;border-radius:99px;padding:3px}
  .segmented button{flex:1;padding:.6rem .3rem;border-radius:99px;font-size:.86rem;font-weight:600;color:var(--color-requiem-muted)}
  .segmented button.on{background:var(--color-requiem-accent);color:#16121d}
  .row{display:flex;align-items:center;gap:.9rem;width:100%;padding:.85rem 1rem;text-align:left}
  .row>span:first-child{flex:1;min-width:0;display:flex;flex-direction:column;gap:.15rem}
  .row small{color:var(--color-requiem-muted);font-size:.82rem;line-height:1.4}
  .switch{flex:none;width:46px;height:28px;border-radius:99px;background:#ffffff26;padding:3px;transition:background .15s}
  .switch span{display:block;width:22px;height:22px;border-radius:50%;background:#fff;transition:transform .15s}
  .switch.on{background:var(--color-requiem-accent)}
  .switch.on span{transform:translateX(18px)}
  .actions{display:flex;gap:.7rem;margin-top:1.2rem}
  .primary,.secondary{flex:1;min-height:46px;padding:.7rem 1rem;border-radius:99px;font-weight:700}
  .primary{background:var(--color-requiem-accent);color:#16121d}
  .secondary{background:#ffffff1a}
  .primary:disabled,.secondary:disabled{opacity:.5}
</style>

<script>
  import {t} from '../lib/i18n.js';
  import {createEventDispatcher, onMount} from 'svelte';
  import {pullRefresh} from '../lib/pullRefresh.js';
  import {mobile} from '../lib/native.js';
  import {artistInitial, artistColor} from '../lib/artistPage.js';
  import {photoCredit} from '../lib/artistPhoto.js';
  import {blocks, isBlocked, loadBlocks, playRadio, setBlocked, stopSuggesting} from '../lib/recommend.js';
  import {showToast} from '../lib/stores/toastStore.js';
  import PhoneToolbar from './PhoneToolbar.svelte';

  // The page of an artist, of the library or of YouTube Music: portrait and name, then what each one has.
  export let name = '', picture = '', about = '', meta = '', loading = false, error = '';
  // Whose the picture is, when its licence asks to say so: {author, license, licenseUrl, page}.
  export let credit = null;
  export let load = () => {};
  const dispatch = createEventDispatcher();
  let missing = '';   // a picture that did not load
  // Without the list the button only blocks, which is what most come to do.
  onMount(() => { if (!$blocks) loadBlocks().catch(() => {}); });
  $: blocked = isBlocked($blocks, name);
  const resume = () => setBlocked({artist: name}, false).catch(e => showToast(e.message, 'error'));
</script>

<section use:pullRefresh={load} class="local-artist" class:phone-artist={mobile}>
  <header class="head">
    {#if mobile}<PhoneToolbar title={name} on:back />
    {:else}<button class="back" data-back aria-label={$t('common.return')} on:click={() => dispatch('back')}><i aria-hidden="true" class="ph ph-arrow-left"></i></button>{/if}
    <div class="who">
      {#if picture && picture !== missing}
        <img class="portrait" src={picture} alt="" referrerpolicy="no-referrer" on:error={() => missing = picture}>
      {:else}
        <span class="portrait initial" style:background={artistColor(name)} aria-hidden="true">{artistInitial(name)}</span>
      {/if}
      <div class="names">
        <p class="eyebrow">{$t('search.artist')}</p>
        <svelte:element this={mobile ? 'h2' : 'h1'} class="name">{name}</svelte:element>
        {#if about}<p class="about">{about}</p>{/if}
        {#if meta}<p class="meta">{meta}</p>{/if}
        {#if photoCredit(credit) && picture && picture !== missing}
          <p class="credit"><a href={credit.page} target="_blank" rel="noopener noreferrer">{$t('artist.photo', {credit: photoCredit(credit)})}</a></p>
        {/if}
      </div>
      <div class="actions">
        {#if name}
          <button class="catalogue" on:click={() => playRadio({artist: name}, name)}><i aria-hidden="true" class="ph ph-radio"></i> {$t('artist.radio')}</button>
          <button class="catalogue" on:click={() => blocked ? resume() : stopSuggesting({artist: name}, name)}>{$t(blocked ? 'recommend.resume' : 'artist.block')}</button>
        {/if}
        <slot name="head" />
      </div>
    </div>
  </header>

  {#if loading}<p class="hint" role="status">{$t('artist.loading')}</p>
  {:else if error}<p class="hint" role="alert">{error} <button class="link" on:click={load}>{$t('common.retry')}</button></p>
  {:else}<slot />{/if}
</section>

<style>
  .local-artist{width:100%;max-width:64rem;margin:0 auto;padding-bottom:24px;overflow-x:hidden}
  .head{padding-top:8px}
  .back{width:48px;height:48px;margin-left:-12px;border-radius:50%;display:grid;place-items:center;font-size:1.4rem}
  .back:hover{background:#ffffff12}
  .who{display:grid;grid-template-columns:auto minmax(0,1fr);align-items:center;column-gap:16px;margin:4px 0 20px;min-width:0}
  .portrait{flex:none;width:96px;height:96px;border-radius:50%;object-fit:cover;background:#2e2e2e}
  .initial{display:grid;place-items:center;font-size:2.4rem;font-weight:700;color:#fff}
  .names{min-width:0}
  .eyebrow{font-size:.75rem;font-weight:600;letter-spacing:.06em;text-transform:uppercase;color:#ffffffa0}
  .names .name{margin:0;font-size:clamp(1.5rem,6vw,2.6rem);font-weight:800;line-height:1.15;overflow-wrap:anywhere}
  .about{color:#ffffffb8;font-size:.9rem;margin-top:.25rem;max-width:60ch;display:-webkit-box;-webkit-line-clamp:2;line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}
  .meta{color:#ffffff99;font-size:.85rem;margin-top:.25rem}
  .credit{color:#ffffff80;font-size:.75rem;margin-top:.25rem;overflow-wrap:anywhere}
  .credit a:hover{text-decoration:underline}
  /* Their own row on a phone, beside the portrait where there is room. */
  .actions{grid-column:1/-1;display:flex;flex-wrap:wrap;gap:8px;margin-top:12px}
  .actions :global(.catalogue){min-height:36px;padding:6px 14px;border-radius:16px;border:1px solid #ffffff33;font-size:.85rem;font-weight:500}
  .local-artist :global(h2){font-size:1.1rem;font-weight:700;margin:20px 0 8px}
  .local-artist :global(.hint){color:#b3b3b3;padding:24px 0;text-align:center}
  @media(min-width:768px){.portrait{width:160px;height:160px}.initial{font-size:3.6rem}.who{column-gap:24px}
    .portrait{grid-row:1/3}.names{align-self:end}.actions{grid-column:2;align-self:start;margin-top:8px}}
</style>

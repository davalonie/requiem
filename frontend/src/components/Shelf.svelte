<script>
  // A row of cards that moves sideways: with a finger, with the arrows at its ends when there is a mouse, or with Tab.
  import {onMount,tick} from 'svelte';
  import {t} from '../lib/i18n.js';
  /** What the row is, for whoever does not see where its arrows are. */
  export let name='';
  /** The same row before its cards arrive: nothing to move. */
  export let still=false;
  let row, before=false, after=false, arrows=[];

  async function measure() {
    if (!row) return;
    const end=row.scrollWidth-row.clientWidth;
    const held=arrows.indexOf(document.activeElement);
    // A pixel of margin: zoomed pages stop between two.
    before=row.scrollLeft>1; after=row.scrollLeft<end-1;
    await tick();
    // The arrow in use goes away at the end of the row. Whoever came with the keyboard stays here.
    if (held>=0&&![before,after][held]) arrows[1-held]?.focus();
  }
  function move(way) {
    const card=row.firstElementChild?.offsetWidth??0;
    const calm=matchMedia('(prefers-reduced-motion: reduce)').matches;
    row.scrollBy({left:way*Math.max(card,row.clientWidth-card),behavior:calm?'auto':'smooth'});
  }
  onMount(()=>{
    const sizes=new ResizeObserver(measure), cards=new MutationObserver(measure);
    sizes.observe(row); cards.observe(row,{childList:true});
    return ()=>{sizes.disconnect(); cards.disconnect();};
  });
</script>

<div class="frame">
  <div class="shelf" bind:this={row} on:scroll={measure} aria-hidden={still||undefined}><slot /></div>
  {#if !still}
    {#if before}<button bind:this={arrows[0]} class="arrow back" aria-label={$t('home.shelfBack',{name})} on:click={()=>move(-1)}><i aria-hidden="true" class="ph-bold ph-caret-left"></i></button>{/if}
    {#if after}<button bind:this={arrows[1]} class="arrow on" aria-label={$t('home.shelfOn',{name})} on:click={()=>move(1)}><i aria-hidden="true" class="ph-bold ph-caret-right"></i></button>{/if}
  {/if}
</div>

<style>
  /* --gutter: the margin of the page, which the row crosses. --column and --gap: its cards. --middle: half a cover. */
  .frame{position:relative;margin:0 calc(-1 * var(--gutter,0px))}
  .shelf{display:grid;grid-auto-flow:column;grid-auto-columns:var(--column,148px);gap:var(--gap,14px);overflow-x:auto;padding:0 var(--start,var(--gutter,0px)) 6px;scroll-snap-type:x proximity;scroll-padding-left:var(--start,var(--gutter,0px));scrollbar-width:none}
  .shelf::-webkit-scrollbar{display:none}
  .shelf>:global(*){scroll-snap-align:start}
  .arrow{display:none}
  @media(hover:hover) and (pointer:fine){
    .arrow{position:absolute;z-index:2;top:calc(var(--middle,74px) - 22px);width:44px;height:44px;min-height:0;display:grid;place-items:center;border-radius:50%;background:#2b2733;color:#fff;font-size:1.1rem;box-shadow:0 4px 16px #000a;transition:background .15s}
    .back{left:max(6px,calc(var(--gutter,0px) - 22px))}
    .on{right:max(6px,calc(var(--gutter,0px) - 22px))}
    .arrow:hover{background:#3d3749}
  }
</style>

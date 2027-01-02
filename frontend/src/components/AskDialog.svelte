<script>
  import {tick} from 'svelte';
  import {t} from '../lib/i18n.js';
  import {question} from '../lib/ask.js';
  let dialog;
  // Over whatever is open, also another dialog: the last one shown is on top.
  $: if(dialog&&$question)void show();
  async function show(){await tick();if($question&&!dialog.open)dialog.showModal();} // Once its button is there to be focused.
  function answer(yes){const asked=$question;question.set(null);dialog.close();asked?.answer(yes);}
</script>
<dialog bind:this={dialog} aria-labelledby="ask-text" on:cancel|preventDefault={()=>answer(false)} on:close={()=>$question&&answer(false)}>
  {#if $question}
    <p id="ask-text">{$question.text}</p>
    <div><button on:click={()=>answer(false)}>{$t('common.cancel')}</button><!-- svelte-ignore a11y_autofocus --><button class="yes" autofocus on:click={()=>answer(true)}>{$question.yes}</button></div>
  {/if}
</dialog>
<style>
  dialog{margin:auto;width:min(420px,calc(var(--page-w,100vw) - 48px));padding:24px;border:0;border-radius:28px;background:#242424;color:#eee}
  dialog::backdrop{background:#000000b3}
  p{font-size:15px;line-height:22px;overflow-wrap:anywhere}
  div{display:flex;justify-content:flex-end;gap:4px;margin-top:20px}
  button{height:40px;padding:0 16px;border-radius:20px;font-size:14px;font-weight:500;color:#c4a3ff}
  button:hover{background:#ffffff14}
  button:focus-visible{outline:2px solid #c4a3ff;outline-offset:2px}
  .yes{background:#c4a3ff;color:#1b1029}
  .yes:hover{background:#d3baff}
</style>

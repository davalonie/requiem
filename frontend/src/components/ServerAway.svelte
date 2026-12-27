<script>
  // Says that the server does not answer, and the way to what plays without it.
  import {t} from '../lib/i18n.js';
  import {desktop} from '../lib/native.js';
  import {openKept} from '../lib/stores/viewStore.js';
  const {reachable}=desktop.kept;
</script>

{#if !$reachable}<p role="status"><i aria-hidden="true" class="ph ph-cloud-slash"></i> <span>{$t('kept.away')}</span><button on:click={openKept}>{$t('kept.see')}</button></p>{/if}

<style>
  p{position:sticky;top:0;z-index:20;display:flex;align-items:center;gap:10px;padding:9px 20px;background:#33284d;font-size:.9rem}
  span{flex:1}
  button{padding:4px 14px;border-radius:999px;background:#ffffff1f;font-weight:600}
  button:hover{background:#ffffff33}
</style>

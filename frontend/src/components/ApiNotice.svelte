<script>
  import {t} from '../lib/i18n.js';
  // The app and the server are updated separately. When the signed-in server and this app no longer speak the same
  // API, say which one to update (the phone asks GET /api/version: ApiCompat.kt). Without connection the app's own
  // offline notices apply, so nothing is shown here.
  import {onMount} from 'svelte';
  import {mobile} from '../lib/native.js';
  let notice = null;
  onMount(async () => {
    try { const result = await mobile?.compat(); if (result && !result.ok && !result.offline) notice = result; }
    catch { /* an older app build without the check, or no session yet */ }
  });
</script>

{#if notice}
  <div class="api-notice" role="alert">
    <p>{notice.message}</p>
    <div>
      {#if notice.update === 'app'}<a href={notice.releases} target="_blank" rel="noopener noreferrer">{$t('notice.downloadApp')}</a>{/if}
      <button on:click={() => notice = null}>{$t('notice.ok')}</button>
    </div>
  </div>
{/if}

<style>
  .api-notice{position:fixed;left:12px;right:12px;top:calc(env(safe-area-inset-top,0px) + 12px);z-index:400;padding:14px 16px;
    border-radius:12px;background:#3a1d1d;color:#fde2e2;box-shadow:0 8px 24px #0009;font-size:14px;line-height:20px}
  .api-notice div{display:flex;justify-content:flex-end;gap:16px;margin-top:8px}
  .api-notice a,.api-notice button{color:var(--color-requiem-accent);font-weight:600}
</style>

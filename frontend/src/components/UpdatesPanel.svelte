<script>
  // Whoever administers decides whether the server looks for newer versions, which is a question to GitHub a day.
  import {onMount} from 'svelte';
  import {t, tr} from '../lib/i18n.js';
  import {call} from '../lib/api.js';
  import SwitchRow from './SwitchRow.svelte';
  let said = null, saving = false, error = '';
  onMount(() => { call('/api/updates').then(answer => said = answer).catch(() => { /* A server that does not know. */ }); });
  async function toggle() {
    saving = true; error = '';
    try { said.server.on = (await call('/api/updates', {method: 'PUT', body: JSON.stringify({on: !said.server.on})})).on; }
    catch { error = tr('update.saveFailed'); }
    finally { saving = false; }
  }
</script>

{#if said?.server}
  <h2>{$t('update.title')}</h2>
  <div class="card">
    <SwitchRow title={$t('update.tell')} hint={$t(said.server.allowed ? 'update.tellHint' : 'update.tellOff', {version: said.version})}
      on={said.server.on && said.server.allowed} disabled={saving || !said.server.allowed} {error} on:click={toggle} />
  </div>
{/if}

<style>
  h2{margin:1.5rem 0 .5rem .25rem;font-size:.78rem;letter-spacing:.08em;text-transform:uppercase;font-weight:700;color:var(--color-requiem-muted)}
  .card{background:#ffffff0a;border-radius:14px;overflow:hidden}
</style>

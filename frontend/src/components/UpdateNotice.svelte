<script>
  // Says when the app or the server is behind, and updates the app where the system lets it (Android).
  import {onMount} from 'svelte';
  import {t, tr} from '../lib/i18n.js';
  import {call} from '../lib/api.js';
  import {mobile, desktop} from '../lib/native.js';
  import {findUpdate, notNow, releasePage, RELEASES} from '../lib/updates.js';

  let notice = null, phase = '', fraction = 0, failed = '';
  const app = mobile ? async () => {
    const said = await mobile.compat();
    return {version: said.version, problem: said.ok || said.offline ? undefined : {message: said.message, update: said.update}};
  } : desktop ? async () => ({version: await desktop.version()}) : null;

  onMount(() => {
    let listening;
    mobile?.addListener('update', e => { phase = e.phase; fraction = e.fraction ?? 0; }).then(l => listening = l);
    findUpdate({app, ask: call}).then(found => notice = found).catch(() => {});
    return () => listening?.remove();
  });
  $: installs = !!mobile?.installUpdate && !!notice?.version && (notice.kind === 'app' || notice.update === 'app');
  $: busy = phase === 'downloading' || phase === 'installing';

  async function install() {
    failed = ''; phase = 'downloading'; fraction = 0;
    try { await mobile.installUpdate({version: notice.version}); }
    catch (error) { failed = error.message || tr('update.failed'); }
    phase = '';
  }
  // Word joiners: a line never ends inside «1.0.0-rc.5».
  const whole = version => version?.replace('-', '\u2060-\u2060');
  function close() { if (notice.version) notNow(notice); notice = null; }
</script>

{#if notice}
  <section class="update" class:phone={mobile} class:problem={notice.kind === 'problem'} role={notice.kind === 'problem' ? 'alert' : 'status'}>
    <i aria-hidden="true" class="ph {notice.kind === 'problem' ? 'ph-warning-circle' : 'ph-arrow-circle-up'}"></i>
    <div class="text">
      {#if notice.kind === 'problem'}<p>{notice.message}</p>
      {:else}<b>{$t(`update.${notice.kind}`, {version: whole(notice.version)})}</b>
        <p>{$t(`update.${notice.kind}Why`, {own: whole(notice.own)})}{#if installs && !busy}{' '}{$t('update.size')}{/if}</p>{/if}
      {#if busy}<p role="status">{$t(`update.${phase}`, {percent: Math.round(fraction * 100)})}</p>
        <div class="bar"><div style:width="{fraction * 100}%"></div></div>{/if}
      {#if failed}<p class="failed" role="alert">{failed}</p>{/if}
      {#if !busy}<div class="actions">
        {#if installs}<button class="go" on:click={install}>{$t(failed ? 'common.retry' : 'update.install')}</button>
        {:else if notice.kind !== 'problem' || notice.update === 'app'}
          <a class="go" href={notice.version ? releasePage(notice.version) : RELEASES} target="_blank" rel="noopener noreferrer">{$t(notice.kind === 'server' ? 'update.news' : 'update.download')}</a>{/if}
        <button on:click={close}>{$t(notice.kind === 'problem' ? 'notice.ok' : 'update.later')}</button>
      </div>{/if}
    </div>
  </section>
{/if}

<style>
  .update{position:fixed;right:20px;bottom:110px;z-index:210;width:min(400px,calc(100vw - 24px));display:flex;gap:14px;padding:18px;border-radius:18px;
    background:#241f30;color:#fff;box-shadow:0 12px 36px #000a;font-size:14px;line-height:20px}
  .update.phone{left:12px;right:12px;width:auto;top:calc(env(safe-area-inset-top,0px) + 12px);bottom:auto}
  .problem{background:#3a1d1d}
  .update>i{font-size:26px;line-height:26px;color:var(--color-requiem-accent)}
  .text{flex:1;min-width:0}
  b{display:block;font-size:15px}
  p{color:#ffffffb8;margin-top:2px}
  .problem p{color:#fde2e2}
  .failed{color:#ffb4b4}
  .bar{height:4px;margin-top:10px;border-radius:2px;background:#ffffff1f;overflow:hidden}
  .bar div{height:100%;background:var(--color-requiem-accent);transition:width .2s}
  .actions{display:flex;flex-wrap:wrap;gap:8px;margin-top:14px}
  .actions>*{min-height:40px;display:inline-flex;align-items:center;padding:0 18px;border-radius:20px;font-weight:600;background:#ffffff14}
  .actions .go{background:var(--color-requiem-accent);color:#16121d}
</style>

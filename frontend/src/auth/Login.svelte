<script>
  import { APP_NAME } from '../lib/brand.js';
  import { createEventDispatcher, onMount } from 'svelte';
  import { call, createAdmin, login, setSession } from '../lib/api.js';
  import { mobileLogin } from '../lib/native.js';
  import { t, tr } from '../lib/i18n.js';

  const dispatch = createEventDispatcher();

  /** Why a sign-in outside this page did not end well: a key of the texts. */
  export let notice = '';

  let username = '';
  let password = '';
  let loading = false;
  let error = notice ? tr(notice) : '';
  let passEl;
  let authentik = false;
  // A new install with no administrator yet (#20): the same form creates the first account.
  let setup = false;
  // On the phone the server is typed here, as in the Kotlin app; the browser already knows its own.
  let server = '';
  let defaultsRead = false;
  onMount(async () => {
    if (mobileLogin) {
      const last = await mobileLogin.defaults().catch(() => ({server: '', username: ''}));
      server = last.server;
      if (last.username) username = last.username;
      defaultsRead = true;
      return;
    }
    call('/api/oidc/config').then(r => authentik = r.enabled).catch(() => {});
    call('/api/setup').then(r => setup = r.needsAdmin).catch(() => {});
  });
  // The Authentik button appears once the typed server offers it.
  let authentikTimer;
  $: if (mobileLogin && defaultsRead) checkAuthentik(server);
  function checkAuthentik(typed) {
    clearTimeout(authentikTimer);
    authentik = false;
    setup = false;
    authentikTimer = setTimeout(async () => {
      const [r, s] = await Promise.all([
        mobileLogin.authentik({server: typed}).catch(() => ({enabled: false})),
        mobileLogin.setup({server: typed}).catch(() => ({needsAdmin: false})),
      ]);
      if (typed === server) { authentik = r.enabled; setup = s.needsAdmin; }
    }, 450);
  }

  async function signInWithAuthentik() {
    loading = true;
    if (mobileLogin) {
      error = '';
      try { await mobileLogin.browserSignIn({server}); }
      catch (e) { error = e.message; }
      loading = false;
      return;
    }
    try {
      const {url} = await call('/api/oidc/web', {method: 'POST'});
      location.assign(url);
    } catch (e) {
      error = e.message;
      loading = false;
    }
  }

  async function doLogin() {
    if (!username.trim() || !password) return;
    loading = true;
    error = '';
    if (mobileLogin) {
      // The phone keeps the session; it opens the library itself once signed in.
      try {
        const who = await mobileLogin.signIn({server, username: username.trim(), password, setup});
        password = '';
        // On a computer it is the same page that goes on.
        if (who) { setSession(who); dispatch('success'); }
      }
      catch (e) { error = e.message || tr('login.failed'); loading = false; }
      return;
    }
    try {
      const result = await (setup ? createAdmin : login)(username.trim(), password);
      setSession(result);
      dispatch('success');
    } catch (e) {
      error = e.status===401 ? tr('login.wrong')
        : e.status===403 && !setup ? tr('login.disabled')
        : e.status===409 && setup ? tr('login.adminExists')
        : (e.message || tr('login.failed'));
      if (e.status===409 && setup) setup = false;
      loading = false;
    }
  }
</script>

<div class="fixed inset-0 bg-requiem-bg flex items-center justify-center p-4 z-50">
  <div class="w-full max-w-sm">
    <div class="flex items-center gap-3 justify-center mb-10">
      <img src="/requiem-192.png" alt="" class="w-10 h-10 rounded-xl" draggable="false">
      <h1 class="font-london text-3xl text-requiem-text">{APP_NAME}</h1>
    </div>
    <div class="bg-requiem-surface rounded-2xl p-8 border border-white/5 shadow-2xl">
      <h2 class="text-xl font-semibold mb-6 text-requiem-text">{$t(setup ? 'login.setupTitle' : 'login.title')}</h2>
      {#if error}
        <div class="mb-4 p-3 rounded-xl bg-red-500/10 text-red-400 text-sm">{error}</div>
      {/if}
      <form on:submit|preventDefault={doLogin}>
        {#if mobileLogin}
          <label class="block mb-4">
            <span class="block text-sm text-requiem-muted mb-1.5 font-medium">{$t('login.server')}</span>
            <input
              type="url"
              bind:value={server}
              autocomplete="url"
              autocapitalize="off"
              spellcheck="false"
              placeholder="https://"
              class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 transition-all border border-white/10"
            >
          </label>
        {/if}
        <label class="block mb-4">
          <span class="block text-sm text-requiem-muted mb-1.5 font-medium">{$t('login.user')}</span>
          <input
            type="text"
            bind:value={username}
            autocomplete="username"
            placeholder={$t('login.user')}
            autofocus
            on:keydown={e => { if (e.key === 'Enter') passEl?.focus(); }}
            class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 transition-all border border-white/10"
          >
        </label>
        <label class="block mb-6">
          <span class="block text-sm text-requiem-muted mb-1.5 font-medium">{$t('login.password')}</span>
          <input
            type="password"
            bind:value={password}
            bind:this={passEl}
            minlength={setup ? 8 : undefined}
            maxlength={setup ? 256 : 1024}
            autocomplete={setup ? 'new-password' : 'current-password'}
            class="w-full bg-requiem-bg text-requiem-text placeholder-requiem-muted rounded-xl py-3 px-4 focus:outline-hidden focus:ring-2 focus:ring-requiem-accent/50 transition-all border border-white/10"
          >
        </label>
        <button
          type="submit"
          disabled={loading}
          class="w-full py-3 bg-requiem-accent hover:bg-requiem-accentHover text-requiem-bg font-semibold rounded-xl transition-colors disabled:opacity-70"
        >
          {#if loading}
            <i class="ph ph-circle-notch animate-spin-slow mr-2"></i>{$t(setup ? 'login.creating' : 'login.submitting')}
          {:else}
            {$t(setup ? 'login.create' : 'login.submit')}
          {/if}
        </button>
      </form>
      {#if authentik && !setup}
        <button class="w-full mt-3 py-3 border border-white/40 text-requiem-text rounded-xl focus-visible:outline-2 focus-visible:outline-requiem-accent" disabled={loading}
          on:click={signInWithAuthentik}>{$t('login.authentik')}</button>
      {/if}
    </div>
    <p class="text-center text-sm text-requiem-muted mt-6">{$t(setup ? 'login.setupHint' : 'login.hint')}</p>
    {#if mobileLogin?.player}
      {#await mobileLogin.player() then {snapshot, simulated}}
        <p class="text-center text-xs text-requiem-muted mt-3" data-session={snapshot.sessionId}>{$t(simulated ? 'login.playerSimulated' : 'login.player', {version: snapshot.version})}</p>
      {:catch}
        <p class="text-center text-xs text-red-400 mt-3" role="alert">{$t('login.playerMissing')}</p>
      {/await}
    {/if}
  </div>
</div>

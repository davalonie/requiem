<script>
  // «Cuentas» (#21): only for Requiem's administrators; the server checks the role on every call.
  import {onMount} from 'svelte';
  import {call} from '../lib/api.js';
  import {accountStatus} from '../lib/accounts.js';

  export let me = '';
  let accounts = [], loadError = '', busy = '', message = '', failed = false;
  let username = '', password = '', resetFor = '', newPassword = '';

  const post = (path, body) => call(path, {method: 'POST', ...(body ? {body: JSON.stringify(body)} : {})});
  async function load() {
    loadError = '';
    try { accounts = (await call('/api/admin/accounts')).accounts; }
    catch (e) { loadError = e.message; }
  }
  async function act(key, work, done) {
    if (busy) return;
    busy = key; message = ''; failed = false;
    try { await work(); message = done; await load(); }
    catch (e) { message = e.status === 409 ? 'Ese nombre ya está en uso.' : e.message; failed = true; await load(); }
    finally { busy = ''; }
  }
  const create = () => act('new', async () => {
    const row = await post('/api/admin/accounts', {username: username.trim(), password});
    username = ''; password = '';
    return row;
  }, `Cuenta de ${username.trim()} creada.`);
  const retry = a => act(a.username, () => post(`/api/admin/accounts/${encodeURIComponent(a.username)}/retry`), 'Reintento terminado.');
  const toggle = a => {
    const off = a.state === 'active';
    if (off && !confirm(`¿Desactivar a ${a.username}? Se cerrarán sus sesiones; su música y su historial se conservan.`)) return;
    act(a.username, () => post(`/api/admin/accounts/${encodeURIComponent(a.username)}/${off ? 'disable' : 'enable'}`),
      off ? `${a.username} desactivada.` : `${a.username} activada.`);
  };
  const reset = a => act(a.username, async () => {
    await post(`/api/admin/accounts/${encodeURIComponent(a.username)}/password`, {password: newPassword});
    resetFor = ''; newPassword = '';
  }, `Acceso de ${a.username} restablecido. Sus sesiones abiertas se han cerrado.`);
  onMount(load);
</script>

<h2>Cuentas</h2>
<div class="card pad accounts">
  {#if loadError}<p class="error" role="alert">No se pudieron leer las cuentas: {loadError} <button class="link" on:click={load}>Reintentar</button></p>{/if}
  {#each accounts as a (a.username)}
    {@const s = accountStatus(a)}
    <div class="account">
      <p class="status"><i aria-hidden="true" class="ph-fill ph-user-circle user" class:off={a.state !== 'active'}></i>
        <span><b>{a.username}{#if a.role === 'admin'}<em>Administrador</em>{/if}{#if a.state !== 'active'}<em class="off">Desactivada</em>{/if}</b>
          <small class:error={!s.ready}>{s.text}</small></span></p>
      {#if a.username !== me}
        <div class="actions">
          {#if s.retry}<button class="chip" disabled={!!busy} on:click={() => retry(a)}>Reintentar</button>{/if}
          <button class="chip" disabled={!!busy} on:click={() => { resetFor = resetFor === a.username ? '' : a.username; newPassword = ''; }}>Restablecer acceso</button>
          <button class="chip" class:warn={a.state === 'active'} disabled={!!busy} on:click={() => toggle(a)}>{a.state === 'active' ? 'Desactivar' : 'Activar'}</button>
        </div>
        {#if resetFor === a.username}
          <form on:submit|preventDefault={() => reset(a)}>
            <label>Nueva contraseña para {a.username}<input type="password" bind:value={newPassword} autocomplete="new-password" minlength="8" required></label>
            <button class="primary" disabled={!!busy || newPassword.length < 8}>Guardar contraseña</button>
          </form>
        {/if}
      {/if}
    </div>
  {/each}
  <form on:submit|preventDefault={create}>
    <p class="muted">Da de alta a otra persona: tendrá su propia biblioteca y sus recomendaciones. Si el alta quedó a medias, repítela con el mismo usuario y contraseña.</p>
    <label>Usuario<input bind:value={username} autocomplete="off" autocapitalize="off" spellcheck="false" pattern={'[\\w.\\-]+'} maxlength="64" required></label>
    <label>Contraseña<input type="password" bind:value={password} autocomplete="new-password" minlength="8" required></label>
    <button class="primary" disabled={!!busy || !username.trim() || password.length < 8}>{#if busy === 'new'}<i aria-hidden="true" class="ph ph-circle-notch spin"></i>{/if} Dar de alta</button>
  </form>
  {#if message}<p class:ok={!failed} class:error={failed} role={failed ? 'alert' : 'status'}>{message}</p>{/if}
</div>

<style>
  .accounts{gap:1rem}
  .account{display:grid;gap:.55rem;padding-bottom:.85rem;border-bottom:1px solid #ffffff12}
  .status{display:flex;align-items:center;gap:.75rem}
  .status>span{flex:1;min-width:0;display:flex;flex-direction:column;gap:.15rem}
  .user{font-size:2.2rem;color:var(--color-requiem-accent)}
  .user.off{color:var(--color-requiem-muted)}
  b{font-weight:600;color:#fff;display:flex;flex-wrap:wrap;align-items:center;gap:.4rem;overflow-wrap:anywhere}
  em{font-style:normal;font-size:.7rem;font-weight:700;padding:.1rem .45rem;border-radius:99px;background:#c4a1ff2e;color:var(--color-requiem-accent)}
  em.off{background:#ffffff1a;color:var(--color-requiem-muted)}
  small,.muted{color:var(--color-requiem-muted);font-size:.85rem;line-height:1.35}
  .error{color:#ffb4a8;font-size:.85rem}
  .ok{color:#9be7c4;font-size:.85rem}
  .actions{display:flex;flex-wrap:wrap;gap:.5rem}
  .chip{padding:.45rem .85rem;border-radius:99px;background:#ffffff12;font-size:.85rem;font-weight:600;color:#fff}
  .chip.warn{color:#ffb4a8}
  .chip:disabled{opacity:.5}
  .primary{display:flex;align-items:center;justify-content:center;gap:.5rem;padding:.7rem 1rem;border-radius:99px;background:var(--color-requiem-accent);color:#16121d;font-weight:700}
  .primary:disabled{opacity:.5}
  .link{text-decoration:underline}
  form{display:grid;gap:.6rem}
  label{display:grid;gap:.3rem;font-size:.85rem;color:var(--color-requiem-muted)}
  input{background:#ffffff12;border-radius:8px;padding:.6rem .75rem;color:#fff}
  h2{margin:1.5rem 0 .5rem .25rem;font-size:.78rem;letter-spacing:.08em;text-transform:uppercase;font-weight:700;color:var(--color-requiem-muted)}
  .card{background:#ffffff0a;border-radius:14px;overflow:hidden}
  .card.pad{padding:1rem;display:grid}
  .spin{animation:spin 1s linear infinite}
  @keyframes spin{to{transform:rotate(360deg)}}
</style>

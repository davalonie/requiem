<script>
  // One setting that is on or off, as a row of a card: the whole row is the button.
  export let title, hint = '', on = false, disabled = false, error = '';
</script>

<button role="switch" aria-checked={on} {disabled} on:click>
  <span class="text"><b>{title}</b><small>{hint}</small>{#if error}<small class="error" role="alert">{error}</small>{/if}</span>
  <span class="switch" class:on aria-hidden="true"><span></span></span>
</button>

<style>
  button{display:flex;align-items:center;gap:.9rem;width:100%;padding:1rem;text-align:left}
  .text{flex:1;min-width:0;display:flex;flex-direction:column;gap:.15rem}
  b{font-weight:600;color:#fff}
  small{color:var(--color-requiem-muted);font-size:.85rem;line-height:1.35}
  .error{color:#ffb4a8}
  .switch{flex:none;width:46px;height:28px;border-radius:99px;background:#ffffff26;padding:3px;transition:background .15s}
  .switch span{display:block;width:22px;height:22px;border-radius:50%;background:#fff;transition:transform .15s}
  .switch.on{background:var(--color-requiem-accent)}
  .switch.on span{transform:translateX(18px)}
</style>

<script>
  import {t} from '../lib/i18n.js';
  import {createEventDispatcher} from 'svelte';
  /** The bar of every page opened from another on the phone: the arrow and the title. */
  export let title = '';
  const dispatch = createEventDispatcher();
</script>

<header class="phone-toolbar"><button class="phone-back" data-phone-back data-back aria-label={$t('common.return')} on:click={() => dispatch('back')}><i aria-hidden="true" class="ph ph-arrow-left"></i></button><h1>{title}</h1></header>

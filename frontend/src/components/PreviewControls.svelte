<script>
  import {t} from '../lib/i18n.js';
  import {previewState,playing,togglePlayPause,stopPreview} from '../lib/stores/playerStore.js';
</script>
{#if $previewState}
  <div class="preview-controls" aria-label={$t('preview.controls')}>
    <span>{$previewState.track.title}<small>{$previewState.note}</small></span>
    <span role="status">{$t($previewState.status==='loading'?'preview.loading':$playing?'preview.listening':'preview.paused')}</span>
    <button on:click={togglePlayPause}>{$t($playing?'preview.pause':'preview.repeat')}</button>
    <button on:click={()=>stopPreview()}>{$t('preview.back')}</button>
  </div>
{/if}
<style>.preview-controls{position:sticky;bottom:0;background:#252031;border:1px solid #786687;border-radius:.65rem;padding:.6rem;display:flex;gap:.5rem;flex-wrap:wrap;align-items:center;z-index:2}.preview-controls span{flex:1;min-width:90px;font-size:.85rem}small{display:block}button{padding:.6rem;border:1px solid #786687;border-radius:.4rem}</style>

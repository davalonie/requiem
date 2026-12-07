<script>
  import {t} from '../lib/i18n.js';
  import {artSize} from '../lib/api.js';
  import {
    currentTrack, currentIndex, playing, shuffleOn, repeatMode, playbackProgress,
    next, prev, togglePlayPause, toggleShuffle, toggleRepeat, seekFraction, closePlayer,
    trackArtUrl, swipeTarget,
  } from '../lib/stores/playerStore.js';
  import { expandedPlayerOpen, queuePanelOpen } from '../lib/stores/uiStore.js';
  import { fmtTime } from '../lib/util.js';
  import {seekKeydown, seekValueText} from '../lib/seekKeys.js';
  import {mobile} from '../lib/native.js';
  import {volume, setLevel, toggleMute, silent, shownLevel, volumeIcon} from '../lib/volume.js';
  import Marquee from './Marquee.svelte';
  import SaveButton from './SaveButton.svelte';
  import {trackSwipe} from '../lib/trackSwipe.js';
  // On a phone, as in the app: cover, title, + / ✓ and play, the progress along the bottom, and a sideways swipe
  // changes song. Wider, the full bar stays (previous, next, shuffle, repeat, queue, time), with + / ✓ for the heart.
  function openExpanded() { expandedPlayerOpen.set(true); }
  // The song a swipe brings in (#16): drawn beside the row and moving with it, from the side it enters.
  let peek = null;
  const onPeek = e => { const track = e.detail ? swipeTarget(e.detail) : null; peek = track ? {step: e.detail, track} : null; };

  $: track = $currentTrack;
  $: visible = !!track;
  $: progress = $playbackProgress.duration
    ? ($playbackProgress.currentTime / $playbackProgress.duration) * 100
    : 0;

  function handleProgressClick(e) {
    const rect = e.currentTarget.getBoundingClientRect();
    seekFraction((e.clientX - rect.left) / rect.width);
  }
</script>

<div
  id="mini-player" use:trackSwipe={{key: `${$currentIndex}|${track?.id ?? ''}`}} on:trackpeek={onPeek} style:touch-action="pan-y"
  class="fixed bottom-0 w-full h-[64px] md:h-[90px] bg-requiem-surface border-t border-white/5 z-50 items-center px-4 md:px-6 gap-4 shadow-[0_-10px_30px_rgba(0,0,0,0.5)] user-select-none {visible ? 'flex' : 'hidden'}"
>
  <!-- Progress bar -->
  <div class="mini-progress absolute bottom-0 md:bottom-auto md:top-0 left-0 w-full h-[3px] md:h-1 bg-requiem-bg group cursor-pointer outline-none focus-visible:outline-2 focus-visible:outline-white focus-visible:outline-offset-2"
    role="slider" tabindex="0" aria-label={$t('player.position')}
    aria-valuemin="0" aria-valuemax={Math.round($playbackProgress.duration || 0)} aria-valuenow={Math.round($playbackProgress.currentTime || 0)}
    aria-valuetext={seekValueText($playbackProgress.currentTime, $playbackProgress.duration)}
    on:click={handleProgressClick} on:keydown={e => seekKeydown(e, $playbackProgress, seekFraction)}>
    <div class="h-full bg-requiem-accent group-hover:bg-requiem-accentHover transition-colors relative" style:width="{progress}%">
      <div class="absolute right-0 top-1/2 -translate-y-1/2 w-3 h-3 bg-white rounded-full opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 shadow-md"></div>
    </div>
  </div>

  <!-- Vinyl record + tonearm -->
  <button aria-label={$t('player.openExpanded')} class="md:hidden shrink-0 w-12 h-12 rounded-md overflow-hidden bg-white/5" on:click={() => expandedPlayerOpen.set(true)}>
    {#if track && trackArtUrl(track,96)}<img src={trackArtUrl(track, artSize(48, 96))} alt="" on:error={e=>e.currentTarget.style.visibility='hidden'} class="w-full h-full object-cover">{/if}
  </button>
  <button aria-label={$t('player.openExpanded')} class="vinyl-wrap shrink-0 relative cursor-pointer hidden md:block" on:click={() => expandedPlayerOpen.set(true)}>
    <!-- Disc -->
    <div class="vinyl-disc" class:spinning={$playing}>
      <!-- Album art label -->
      <div class="vinyl-label">
        {#if track && trackArtUrl(track,96)}<img src={trackArtUrl(track, 96)} alt="" on:error={e=>e.currentTarget.style.visibility='hidden'} class="w-full h-full object-cover">{/if}
      </div>
      <!-- Spindle hole -->
      <div class="vinyl-hole"></div>
    </div>
    <!-- Tonearm -->
    <div
      class="tonearm"
      style="transform-origin: top center; transition: transform 0.4s cubic-bezier(0.34,1.56,0.64,1); transform: {$playing ? 'rotate(24deg)' : 'rotate(-20deg)'};"
    ></div>
  </button>

  <!-- Track info -->
  <!-- svelte-ignore a11y-click-events-have-key-events a11y-no-static-element-interactions -->
  <div class="flex-1 min-w-0 cursor-pointer touch-pan-y" on:click={openExpanded}>
    <Marquee text={track?.title ?? $t('player.nothing')} cls="text-sm font-semibold text-white" />
    <Marquee text={track?.artist ?? $t('player.pick')} cls="text-xs text-requiem-muted" />
  </div>

  <!-- Controls -->
  <div class="flex items-center gap-3 shrink-0">
    <SaveButton {track} />
    <button aria-label={$t('player.previous')} on:click={prev} class="hidden md:block text-requiem-muted hover:text-white transition-colors">
      <i class="ph-fill ph-skip-back text-xl"></i>
    </button>
    <button aria-label={$t($playing ? 'player.pause' : 'player.playAudio')} on:click={togglePlayPause} class="play-btn rounded-full flex items-center justify-center">
      <!-- The Material PlayArrow / Pause icons of the Kotlin mini player: an icon only, no ring. -->
      <svg viewBox="0 0 24 24" width="24" height="24" aria-hidden="true"><path d={$playing ? 'M6 19h4V5H6v14zm8-14v14h4V5h-4z' : 'M8 5v14l11-7z'} fill="currentColor"/></svg>
    </button>
    <button aria-label={$t('player.next')} on:click={next} class="hidden md:block text-requiem-muted hover:text-white transition-colors">
      <i class="ph-fill ph-skip-forward text-xl"></i>
    </button>
    <button aria-label={$t('player.shuffle')} aria-pressed={$shuffleOn} on:click={toggleShuffle}
      class="hidden md:flex transition-colors {$shuffleOn ? 'text-requiem-accent' : 'text-requiem-muted hover:text-white'}">
      <i class="ph ph-shuffle text-xl"></i>
    </button>
    <button aria-label={$t('player.repeat',{mode:$repeatMode})} on:click={toggleRepeat}
      class="hidden md:flex transition-colors {$repeatMode !== 'off' ? 'text-requiem-accent' : 'text-requiem-muted hover:text-white'}">
      <i class="ph {$repeatMode === 'one' ? 'ph-repeat-once' : 'ph-repeat'} text-xl"></i>
    </button>
    <button aria-label={$t('player.openQueue')} on:click={() => queuePanelOpen.set(true)}
      class="hidden md:flex text-requiem-muted hover:text-white transition-colors">
      <i class="ph ph-list text-xl"></i>
    </button>
    {#if !mobile}
      <!-- Requiem's own volume, as a desktop player's bar: the speaker mutes and restores; the slider shows from lg up. -->
      <div class="hidden md:flex items-center gap-2 shrink-0">
        <button aria-label={$t('player.mute')} aria-pressed={silent($volume)} title={$t(silent($volume) ? 'player.unmute' : 'player.mute')}
          on:click={() => volume.update(toggleMute)} class="flex text-requiem-muted hover:text-white transition-colors">
          <i class="ph {volumeIcon($volume)} text-xl"></i>
        </button>
        <input type="range" min="0" max="100" step="5" aria-label={$t('player.volume')} aria-valuetext="{shownLevel($volume)} %"
          value={shownLevel($volume)} on:input={e => volume.update(s => setLevel(s, e.currentTarget.valueAsNumber / 100))}
          class="volume hidden lg:block w-24 accent-requiem-accent cursor-pointer">
      </div>
    {/if}
    <span class="hidden md:inline text-sm text-requiem-muted tabular-nums">
      {fmtTime($playbackProgress.currentTime)} / {fmtTime($playbackProgress.duration)}
    </span>
    <button aria-label={$t('player.close')} on:click={closePlayer} class="hidden md:block text-requiem-muted hover:text-white transition-colors shrink-0">
      <i class="ph ph-x text-xl"></i>
    </button>
  </div>
  {#if peek}
    <div class="mini-peek md:hidden" class:previous={peek.step < 0} aria-hidden="true">
      <span class="peek-art">{#if trackArtUrl(peek.track, 96)}<img src={trackArtUrl(peek.track, artSize(48, 96))} alt="" on:error={e=>e.currentTarget.style.visibility='hidden'}>{/if}</span>
      <span class="peek-text"><b>{peek.track.title ?? ''}</b><small>{peek.track.artist ?? ''}</small></span>
    </div>
  {/if}
</div>

<style>
  /* The whole row follows a sideways swipe, as the app's Row did; the progress bar stays put. */
  #mini-player > :not(.mini-progress) { translate: var(--track-swipe, 0px) 0; }
  #mini-player { overflow-x: clip; }
  /* The incoming song follows the finger with the rest: the next one as a whole row on the right, the previous one
     close to the left of the current song, title first, so it can be read before letting go. Once the swipe
     changes song it takes the row's place until the player has moved to it. */
  #mini-player > .mini-peek { position: absolute; top: 0; bottom: 3px; left: 100%; width: 100%; display: flex; align-items: center;
    gap: 1rem; padding: 0 1rem; translate: var(--track-swipe, 0px) 0; pointer-events: none; }
  #mini-player > .mini-peek.previous { left: auto; right: 100%; width: max-content; max-width: calc(100% - 120px); }
  #mini-player:global(.track-settling) > :not(.mini-progress):not(.mini-peek) { visibility: hidden; }
  #mini-player:global(.track-settling) > .mini-peek { left: 0; right: auto; translate: none; }
  .peek-art { width: 48px; height: 48px; flex: none; border-radius: 6px; overflow: hidden; background: #ffffff0d; }
  .peek-art img { width: 100%; height: 100%; object-fit: cover; }
  .peek-text { min-width: 0; display: flex; flex-direction: column; }
  .peek-text b, .peek-text small { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .peek-text b { font-size: .875rem; font-weight: 600; color: #fff; }
  .peek-text small { font-size: .75rem; color: var(--color-requiem-muted); }
  :global(.capacitor) #mini-player > .mini-peek { padding: 0 8px 2px 12px; gap: 12px; }
  :global(.capacitor) .peek-art { width: 44px; height: 44px; border-radius: 8px; background: #2e2e2e; }
  /* ── Vinyl wrap ───────────────────────────────── */
  .vinyl-wrap {
    width: 80px;
    height: 68px;
  }

  /* ── Record disc ──────────────────────────────── */
  .vinyl-disc {
    position: absolute;
    left: 0;
    top: 0;
    width: 68px;
    height: 68px;
    border-radius: 50%;
    background: radial-gradient(circle,
      #1c1c1f 0% 29%,
      #4b4b52 29% 31%,
      #2c2c31 31% 39%,
      #4b4b52 39% 41%,
      #2c2c31 41% 48%,
      #4b4b52 48% 50%,
      #2c2c31 50% 100%
    );
    box-shadow:
      0 4px 20px rgba(0, 0, 0, 0.85),
      0 0 0 2px rgba(255, 255, 255, 0.18);
    animation: vinyl-spin 3s linear infinite;
    animation-play-state: paused;
  }

  .vinyl-disc.spinning {
    animation-play-state: running;
  }

  @keyframes vinyl-spin {
    to { transform: rotate(360deg); }
  }

  /* ── Album art label ──────────────────────────── */
  .vinyl-label {
    position: absolute;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    width: 36px;
    height: 36px;
    border-radius: 50%;
    overflow: hidden;
    background: #09090b;
    box-shadow: 0 0 0 1px rgba(255, 255, 255, 0.1);
  }

  /* ── Spindle hole ─────────────────────────────── */
  .vinyl-hole {
    position: absolute;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #09090b;
    box-shadow: inset 0 1px 3px rgba(0, 0, 0, 1);
    z-index: 1;
  }

  /* ── Tonearm ──────────────────────────────────── */
  .tonearm {
    position: absolute;
    top: 1px;
    right: 1px;
    width: 3px;
    height: 34px;
    border-radius: 2px;
    background: linear-gradient(to bottom, #a1a1aa 0%, #71717a 65%, #c4a3ff 82%, #8b5cf6 100%);
  }

  /* Pivot head */
  .tonearm::before {
    content: '';
    position: absolute;
    top: -5px;
    left: 50%;
    transform: translateX(-50%);
    width: 9px;
    height: 9px;
    border-radius: 50%;
    background: radial-gradient(circle, #d4d4d8 0%, #71717a 100%);
    box-shadow: 0 0 0 1px rgba(255, 255, 255, 0.12), 0 2px 4px rgba(0, 0, 0, 0.6);
  }

  /* ── Play / Pause button ──────────────────────── */
  .play-btn {
    width: 48px;
    height: 48px;
    flex: none;
    color: #c4a3ff;
  }

</style>

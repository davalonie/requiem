import { desktop, mobile } from '../native.js';
import {tr} from '../i18n.js';
import { command, observeNativePlayer, holdPlaying, nativeSteps } from './nativePlayback.js';
import { writable, derived, get } from 'svelte/store';
import { call, streamUrl, coverArtUrl, library as libApi } from '../api.js';
import { retainListen, flushListens } from '../listenDelivery.js';
import { accountKey, fromQueueTrack, toQueueTrack } from '../homelab.js';
import { createTrackPreparation } from '../trackPreparation.js';
import { showToast as toast } from './toastStore.js';
import {connectMediaSession,mediaMetadata} from '../mediaSession.js';
import {bindVolume} from '../volume.js';
import { loadCore, newCopies } from '../playback/core.js';
import { createCopies, createSavingPreparation } from '../playback/copies.js';
import { createPlaybackHost } from '../playback/host.js';
import { createAudioEngine } from '../playback/audioEngine.js';
import { keepShuffleMode, shuffleMode } from '../shuffleMode.js';

// The phone plays through its native player (nativePlayback.js). The browser plays through
// Requiem Core compiled to WebAssembly (#65, #68): Core decides the queue, its order and every
// change of song; this file shows its state and carries out what it asks with one audio element.

export const previewState = writable(null);
export const songDownloads = writable({});
export const serverDownloads = writable({});
export const offlineProblem = writable(null);
export const listenProblem = writable(null);
export const sleepTimer = writable({});
// Play order, hand-picked entries and suggestions of the queue, from the native player or Core.
export const nativeQueueOrder = writable({});
export const playbackTiming = writable(null);
// 'loading' from the press until audio flows, 'error' when the source failed; '' otherwise.
export const playbackState = writable('');
let startedAt=0, recentRecorded=false, waitingSince=0;
function beginTiming(preview){startedAt=performance.now();waitingSince=0;playbackTiming.set({preview,clickToPlayingMs:null,metadataMs:null,waitingCount:0,bufferMs:0,error:false});}
export const queue = writable([]);
export const currentIndex = writable(-1);
export const playing = writable(false);
export const shuffleOn = writable(false);
export const repeatMode = writable('off'); // 'off' | 'one' | 'all'
export const playbackProgress = writable({ currentTime: 0, duration: 0 });
export const continueSimilar = writable(true);

// Derived: current track
export const currentTrack = derived(
  [queue, currentIndex, previewState],
  ([$queue, $index, $preview]) => $preview?.track || ($index >= 0 ? $queue[$index] ?? null : null),
);

let _audio = null;
let mediaCleanup=()=>{};
let volumeCleanup=()=>{};

// Core says what is sounding and what counts as a listen (#69). The library hears of its own songs
// (Navidrome's play counts and recently played); the private history keeps every source.
let _listenWarned = false;

function _scrobble(track, submission) {
  if (!isPreview(track)) libApi('scrobble', { id: track.id, submission: String(submission) }).catch(() => {});
}

function onListen(listen, track) {
  const saved=retainListen(host.account,{id:listen.id,track:{...fromQueueTrack(track),duration:listen.duration},
    started_at:listen.startedAt,listened_seconds:listen.seconds});
  if (!saved && !_listenWarned) toast(tr('player.listenStorage'), 'error');
  _listenWarned=!saved;
  _scrobble(track,true);
}

export function isPreview(track) {
  return !!track?._previewUrl;
}

export function trackArtUrl(track, size) {
  if (!track) return '';
  if (isPreview(track)) return track._previewThumb || '';
  return track.coverArt ? coverArtUrl(track.coverArt, size) : '';
}

// A lost connection is retried from the same position after these delays (per song).
let RECOVERY_DELAYS=[1500,4000];
export function _setRecoveryDelaysForTest(delays){RECOVERY_DELAYS=delays;}
// A library song comes in the copy Core chooses for this connection (#70); an outside one has a single copy.
let copies=null;
const sourceUrl=(track,resumed=false)=>isPreview(track)?track._previewUrl:copies?copies.url(track.id,resumed):streamUrl(track.id);
const otherUrl=(track,url)=>isPreview(track)?null:copies?.other(track.id,url)??null;
const storage=()=>typeof localStorage==='undefined'?null:localStorage;

// ── Requiem Core ──────────────────────────────────────────────────────────

let Session=null, coreLoading=null, host=null, engine=null, previewNote='';
let waitingNetwork=false; // The queue stopped at its place because there is no connection.
const dismissed=[];

/** Starts loading the module; a failed load is tried again at the next press. */
function loadSession(){
  coreLoading ??= loadCore().then(S=>{Session=S;return S;}).catch(()=>{coreLoading=null;toast(tr('player.coreFailed'),'error');return null;});
  return coreLoading;
}
export function _setCoreForTest(S){Session=S;coreLoading=Promise.resolve(S);}

/** The session of the account signed in now; another account starts its own. */
function session(){
  const owner=accountKey();
  if(!Session||!_audio||!owner)return null;
  if(host?.account===owner)return host;
  host?.close();
  let warned=false;
  host=createPlaybackHost({Session,account:owner,engine,storage:storage(),suggest,decorate,onChange:publish,onLoad,onSkips,onListen,onNowPlaying:track=>_scrobble(track,false),
    // Without room in the browser the music goes on; only the next visit starts without this queue.
    onStorageError:()=>{if(!warned){warned=true;toast(tr('player.queueStorage'),'error');}},
    capabilities:{mediaControls:!!desktop||typeof navigator!=='undefined'&&!!navigator.mediaSession}});
  host.account=owner;
  copies=createCopies(newCopies(),owner,{audio:_audio});
  if(desktop)host.device(desktop.kept.online(),desktop.kept.ready());
  else if(typeof navigator!=='undefined'&&navigator.onLine===false)host.device(false);
  migrateLastTrack(host,owner);
  publish(host.view());
  return host;
}

/** Runs `fn` with the session now, or once Core has loaded (the first press after opening the page). */
function withSession(fn){
  const now=session();
  if(now)return fn(now);
  return loadSession().then(()=>{const later=session();return later?fn(later):undefined;});
}

const decorate=(track,entry)=>entry.origin==='suggestion'&&!track._from?{...track,_from:tr('player.similar')}:track;

function publish(view){
  queue.set(view.queue);
  currentIndex.set(view.currentIndex);
  nativeQueueOrder.set({order:view.order,handPicked:view.handPicked,automatic:view.automatic});
  shuffleOn.set(view.shuffle);
  repeatMode.set(view.repeat);
  continueSimilar.set(view.continuation);
  previewState.set(view.preview?{track:view.preview.track,status:view.preview.status,note:previewNote||tr('player.previewNote')}:null);
  const waiting=view.failed&&view.error?.code==='networkUnavailable';
  if(!view.preview)playbackState.set(waiting?'offline':view.failed?'error':view.loading?'loading':'');
  // An element left without its source stops without a `pause` event.
  if(view.failed&&!view.preview)playing.set(false);
  if(waiting&&!waitingNetwork)toast(tr('player.lost'),'error');
  waitingNetwork=waiting;
  if(_audio&&!_audio.src&&view.durationMs)playbackProgress.set({currentTime:view.positionMs/1000,duration:view.durationMs/1000});
  prepareNext(view);
}

function onLoad(){beginTiming(false);recentRecorded=false;}

// Rapid skips arrive grouped once they settle: suggestions skipped that way are not offered again.
function onSkips(entries){
  for(const e of entries)if(e.origin==='suggestion'){dismissed.push(`${e.track._musicTrack?.source||'navidrome'}:${e.track._musicTrack?.source_id||e.track.id}`);if(dismissed.length>200)dismissed.shift();}
}

// «Continuar con música similar»: Core asks; the server chooses; Core decides whether to append.
async function suggest(request,known){
  const seeds=[...request.seeds].reverse();
  const artists=[...new Set(seeds.map(t=>t.artist).filter(Boolean))].slice(0,3);
  const video=seeds.find(t=>t.source==='youtube')?.id;
  const exclude=[...new Set([...known.queued,...known.heard,...dismissed])].slice(-600);
  const ended=known.last&&fromQueueTrack(known.last);
  const r=await call('/api/home/continue',{method:'POST',body:JSON.stringify({artists,...(ended?{track:ended}:{}),...(video&&seeds[0].source==='youtube'?{videoId:video}:{}),exclude})});
  if(r?.enabled===false)return [];
  return (r?.items||[]).map(i=>({...toQueueTrack(i.track,i.cover),_from:tr('player.similar')}));
}

/** 0.X kept only the last song per account: it becomes a one-song paused queue, once. */
function migrateLastTrack(h,owner){
  const key=`music:last-track:${owner}`;
  try{
    const saved=storage()?.getItem(key);
    if(!saved)return;
    storage().removeItem(key);
    if(h.view().queue.length)return;
    const {track,currentTime}=JSON.parse(saved);
    if(track?.id)h.replace([track],0,{play:false,positionMs:Math.max(0,Math.round((currentTime||0)*1000))});
  }catch{/* A damaged old entry is simply dropped. */}
}

export function initAudio(audioEl) {
  if (mobile) return observeNativePlayer({queue, currentIndex, playing, playbackProgress, shuffleOn, repeatMode, continueSimilar, playbackState, previewState, sleepTimer, nativeQueueOrder, songDownloads, serverDownloads, offlineProblem, listenProblem});
  preparation.reset();
  engine?.destroy(); host?.close(); host=null;
  _audio = audioEl;
  engine=createAudioEngine(_audio,{sourceUrl,otherUrl,recoveryDelays:()=>RECOVERY_DELAYS,
    report:event=>host?.player(event),
    onLoad:action=>{
      if(action.loadId&&!action.entryId){beginTiming(true);previewNote='';} // A preview.
    },
    onAutoplayBlocked:()=>toast(tr('player.pressPlay')),
    onReconnecting:()=>{playbackState.set('loading');toast(tr('player.reconnecting'));},
    onFailed:lost=>{
      preparation.cancel();
      playbackTiming.update(t=>t?{...t,error:true}:t);
      // Core moves on to the next song when there is one; the message says which happened.
      queueMicrotask(()=>{if(!waitingNetwork)toast(tr(host?.view().failed?(lost?'player.lost':'player.unavailable'):'player.skipped'),'error');});
    },
    onPreview:status=>{if(status==='fromStart'){previewNote=tr('player.previewFromStart');host?.setPreviewStatus('loading');}else host?.setPreviewStatus(status);},
  });
  // The level chosen in the bar applies to every song and preview: they all play through this one element.
  volumeCleanup(); volumeCleanup=bindVolume(_audio,storage());

  // Lock screen, notification and headset buttons. A preview is not announced as the queue.
  // They name the song they saw, so a press racing the end of a song never advances twice.
  const nav=desktop?.navigator??(typeof navigator==='undefined'?null:navigator);
  const seen=()=>host?.snapshot.current?{expectedCurrent:host.snapshot.current}:{};
  const media=connectMediaSession(nav,desktop?Object:typeof MediaMetadata==='undefined'?undefined:MediaMetadata,{
    play:()=>{if(_audio.paused)withSession(h=>h.command('play',{},'lockScreen'));},
    pause:()=>{if(!_audio.paused)withSession(h=>h.command('pause',{},'lockScreen'));},
    next:()=>withSession(h=>h.command('next',seen(),'mediaButton')),prev:()=>withSession(h=>h.command('previous',seen(),'mediaButton')),
    seekTo:seconds=>{if(_audio.duration)seekTo(Math.min(Math.max(seconds,0),_audio.duration));},
  });
  mediaCleanup();
  const stopTrack=currentTrack.subscribe(track=>media.update(mediaMetadata(track,trackArtUrl(track,512))));
  const report=()=>media.position(_audio.duration,_audio.currentTime,_audio.playbackRate);
  const onPlayState=()=>{media.playing(!_audio.paused);report();};
  for(const name of ['play','pause','ended'])_audio.addEventListener(name,onPlayState);
  for(const name of ['durationchange','seeked','ratechange'])_audio.addEventListener(name,report);
  mediaCleanup=()=>{stopTrack();for(const name of ['play','pause','ended'])_audio?.removeEventListener(name,onPlayState);for(const name of ['durationchange','seeked','ratechange'])_audio?.removeEventListener(name,report);};

  _audio.addEventListener('playing', () => {
    const context=get(currentTrack)?._playlist;
    if(context && !get(previewState) && !recentRecorded){recentRecorded=true;void call('/api/recent-playlists',{method:'POST',body:JSON.stringify(context)}).catch(()=>{});}
    const now=performance.now();
    playbackTiming.update(t=>t?{...t,clickToPlayingMs:t.clickToPlayingMs??(startedAt?now-startedAt:null),bufferMs:t.bufferMs+(waitingSince?now-waitingSince:0)}:t);
    startedAt=0;waitingSince=0;
    if(!get(previewState)){playbackState.set('');if(host)prepareNext(host.view());}
  });
  _audio.addEventListener('loadedmetadata',()=>{if(startedAt)playbackTiming.update(t=>t?{...t,metadataMs:performance.now()-startedAt}:t);});
  _audio.addEventListener('waiting',()=>{if(!get(previewState))playbackState.set('loading');if(!waitingSince){waitingSince=performance.now();playbackTiming.update(t=>t?{...t,waitingCount:t.waitingCount+1}:t);}});
  _audio.addEventListener('play', () => playing.set(true));
  _audio.addEventListener('pause', () => {
    preparation.cancel();
    playing.set(false);
  });
  _audio.addEventListener('ended',()=>playing.set(false));
  _audio.addEventListener('timeupdate', () => {
    playbackProgress.set({
      currentTime: _audio.currentTime,
      duration: _audio.duration || 0,
    });
  });

  window.addEventListener('beforeunload', saveLastTrack);
  // A computer asks its server, which may be away with the network on.
  if(desktop)desktop.kept.follow((online,ready)=>{host?.device(online,ready);if(online)void flushListens();});
  else{
    window.addEventListener('offline',()=>host?.device(false));
    window.addEventListener('online',()=>host?.device(true));
  }
  void loadSession().then(()=>session());
  void flushListens();
}

// External songs need their source resolved before the first byte (about 1.5 s). Asking the
// server to resolve the next one while the current plays removes that wait from the transition.
// One song ahead only; the server may buffer audio in memory. It is not a listen.
const preparation=createTrackPreparation((id,signal)=>call(`/api/preview/${id}/prepare`,{method:'POST',signal}),{ownerNow:accountKey});
const externalId=track=>track?._previewUrl?.match(/^\/api\/preview\/([\w-]{11})$/)?.[1];
const prepareSaving=createSavingPreparation(ids=>call('/api/stream/preparar',{method:'POST',body:JSON.stringify({ids})}));
/** The songs Core will play after this one, as it ordered them. */
function following(view,count){
  if(view.repeat==='one'||view.currentIndex<0)return [];
  const at=view.order.indexOf(view.currentIndex);
  const later=[...view.order.slice(at+1),...(view.repeat==='all'?view.order.slice(0,at+1):[])];
  return later.slice(0,count).map(i=>view.queue[i]);
}
const upcoming=view=>following(view,1)[0]??null;
function prepareNext(view){
  if(!_audio||_audio.paused||view.preview){preparation.cancel();return;}
  preparation.prepare(accountKey(),externalId(upcoming(view)));
  if(copies?.saving())prepareSaving([...new Set(following(view,2).filter(t=>!isPreview(t)).map(t=>t.id))]);
}

export async function loadPlaybackSettings(){
  let on=true;
  try{on=(await call('/api/home/settings')).continue_similar!==false;}catch{return;}
  continueSimilar.set(on);
  if(!mobile)void withSession(h=>h.snapshot.continuation.enabled===on||h.command('setContinuation',{enabled:on}));
}
/** Switching it off takes upcoming suggestions out of the queue; the one sounding now stays. */
export function setContinueSimilar(on){
  continueSimilar.set(!!on);
  preparation.cancel();
  return withSession(h=>h.command('setContinuation',{enabled:!!on}));
}
export async function saveContinueSimilar(on){
  if (mobile) return command('similar', {enabled:on});
  const before=get(continueSimilar);
  await setContinueSimilar(on);
  try{await call('/api/home/settings',{method:'PUT',body:JSON.stringify({continue_similar:!!on})});}
  catch(e){await setContinueSimilar(before);throw e;}
}

export function prepareTrack(track){
  if (mobile) {
    const videoId = externalId(track);
    if (videoId) void mobile.command({action:'prepare',videoId}).catch(()=>{});
    return;
  }
  // Browsing another list must not displace preparation of the playing queue.
  if(get(previewState)||(_audio&&!_audio.paused))return;
  preparation.prepare(accountKey(),externalId(track));
}

export async function beginPlayRequest() {
  return mobile ? (await mobile.command({action:'beginPlay'})).epoch : undefined;
}

/** The song a swipe that way would play (#16): the native player's or Core's own order. */
export function swipeTarget(direction) {
  const list = get(queue);
  if (mobile) {
    const steps = get(nativeSteps);
    const at = direction > 0 ? steps.nextIndex : steps.previousIndex;
    return at >= 0 ? list[at] || null : null;
  }
  const view=host?.view();
  if(!view||view.currentIndex<0||view.order.length<2)return null;
  if(direction>0)return upcoming(view);
  if((_audio?.currentTime||0)>3)return null; // Previous starts the song again.
  const at=view.order.indexOf(view.currentIndex);
  const before=view.order[at-1]??(view.repeat==='all'?view.order.at(-1):undefined);
  return before===undefined?null:view.queue[before]||null;
}

export function swipeTrack(direction) {
  if (mobile) return command('step',{direction});
  return direction > 0 ? next() : prev();
}

export function playQueue(tracks, startIndex = 0, epoch = undefined) {
  if (mobile) {
    if (tracks.length) void command('play', {tracks, index:startIndex, epoch, playlistId:tracks[startIndex]?._playlist?.id,
      kind:tracks[startIndex]?._playlist?.kind, from:tracks[startIndex]?._from});
    return;
  }
  if (!tracks.length || !Number.isInteger(startIndex) || startIndex < 0 || startIndex >= tracks.length) return;
  const list=[...tracks]; // Playback is a snapshot, independent from editor mutations.
  return withSession(h=>{
    if(h.snapshot.preview)h.command('endPreview');
    h.replace(list,startIndex);
  });
}

// Normal external playback remains a full track; explicit audition is separate.
export function playPreviewTrack(track) {
  if (track) playQueue([track]);
}

export function audition(track, resumeAfter = false) {
  if (mobile) {
    const current = get(previewState)?.track;
    if (current && (current.id === track.id || (current._musicTrack && current._musicTrack.source === track._musicTrack?.source && current._musicTrack.source_id === track._musicTrack?.source_id))) return stopPreview();
    return command('audition', {track, resumeAfter});
  }
  if(!track || !_audio) return;
  const shown=get(previewState);
  // The same candidate again pauses it while it sounds; once paused, it plays again from the middle.
  if(shown?.track?._previewUrl===track._previewUrl && shown?.track?.id===track.id && (!_audio.paused || shown.status==='loading')){pausePreview();return;}
  preparation.cancel();
  return withSession(h=>{
    const ref=h.known(track);
    engine.sync(); // Back returns to this very second.
    if(ref)h.command('preview',{track:ref,resumeAfter:false});
  });
}

export function pausePreview(){
  if (mobile) return get(playing) && get(previewState) ? command('toggle') : undefined;
  if(!get(previewState))return;
  engine?.pausePreview();
}

/** Back to the queue: it returns paused at the same second (0.X). */
export function stopPreview(){
  if (mobile) return command('stopAudition', {resume:true});
  if(!host?.snapshot.preview)return;
  host.command('endPreview');
}

export function playNext(track){
  if (mobile) return command('playNext', {track});
  if(!track)return null;
  return withSession(h=>{const ref=h.known(track);return ref?h.command('playNext',{tracks:[ref]}).added[0]??null:null;});
}
export function undoPlayNext(token){
  if (mobile) return Promise.resolve(token).then(entry => entry?.token && command('undo', {token:entry.token}));
  const undo=entry=>entry&&withSession(h=>h.command('undoQueued',{entryId:entry}));
  return typeof token?.then==='function'?token.then(undo):undo(token);
}

/** Play from a list header, as in the app: in order, or, with shuffle on, from a random song of the list. */
export function playList(tracks, epoch = undefined) {
  if (!tracks.length) return;
  playQueue(tracks, get(shuffleOn) ? firstShuffled(tracks.length) : 0, epoch);
}

export const firstShuffled = (length, random = Math.random) => Math.min(length - 1, Math.floor(random() * length));

export function next() {
  if (mobile) return command('next');
  return withSession(h=>h.command('next'));
}

// Plays the entry tapped in the queue, by its position: a song that is queued twice plays the one tapped.
export function jumpTo(qIdx) {
  if (mobile) return command('jump', {index:qIdx});
  if (!Number.isInteger(qIdx) || qIdx < 0 || qIdx >= get(queue).length || qIdx === get(currentIndex)) return;
  return withSession(h=>{const entry=h.entryAt(qIdx);if(entry)h.command('skipTo',{entryId:entry});});
}

export function prev() {
  if (mobile) return command('previous');
  return withSession(h=>{engine.sync();return h.command('previous');}); // Past 3 s it starts the song again.
}

export function togglePlayPause() {
  if (mobile) {
    // The icon changes on the tap; the native player confirms it a few tens of milliseconds later.
    if (get(currentTrack) || get(previewState)) { playing.update(p => !p); holdPlaying(get(playing)); }
    return command('toggle');
  }
  if (!_audio) return;
  const preview=get(previewState);
  if(preview){if(_audio.paused)return audition(preview.track);pausePreview();return;}
  return withSession(h=>h.command(_audio.paused||!h.snapshot.playWhenReady?'play':'pause'));
}

function seekTo(seconds){
  withSession(h=>h.command('seek',{positionMs:Math.max(0,Math.round(seconds*1000))}));
}

export function seekFraction(fraction) {
  if (mobile) return command('seek', {fraction});
  if (_audio && _audio.duration) {
    seekTo(fraction * _audio.duration);
    // The new position at once, not at the next timeupdate: a held arrow key adds up its jumps.
    playbackProgress.update(p => ({...p, currentTime: _audio.currentTime, duration: _audio.duration}));
  }
}

export function toggleRepeat() {
  if (mobile) return command('repeat');
  const modes = ['off', 'one', 'all'];
  const mode=modes[(modes.indexOf(get(repeatMode)) + 1) % modes.length];
  return withSession(h=>h.command('setRepeat',{mode}));
}

/** Android's shuffle: the song playing and the hand-picked ones stay first. */
export function toggleShuffle() {
  if (mobile) return command('shuffle');
  return withSession(h=>h.command('setShuffle',{mode:h.snapshot.shuffle==='off'?get(shuffleMode):'off'}));
}

/** «Clásico» or «Inteligente» in Ajustes: with shuffle on, what remains is ordered again at once. */
export async function setShuffleMode(mode) {
  if (mobile) await mobile.changeDeviceSetting({setting:'shuffleMode',value:mode});
  keepShuffleMode(mode);
  if (!mobile && get(shuffleOn)) await withSession(h=>h.command('setShuffle',{mode}));
}

export function toggleLike() {
  if (mobile) return command('like');
  return toggleTrackLike(get(currentTrack));
}

export async function toggleTrackLike(track) {
  if (!track || isPreview(track)) return;
  const isLiked = !!track.starred;
  try {
    await libApi(isLiked ? 'unstar' : 'star', { id: track.id });
    // Every entry of that song shows the change, whatever plays now.
    const {_queueEntry, _auto, ...details} = track;
    host?.update({...details, starred: isLiked ? undefined : new Date().toISOString()});
  } catch (e) {
    console.error('like toggle failed:', e);
  }
}

export function addToQueue(track, atEnd = false) {
  if (mobile) return command(atEnd ? 'end' : 'add', {track});
  if (!track) return;
  if (!get(queue).length || get(currentIndex) === -1) return playQueue([track], 0);
  return withSession(h=>{const ref=h.known(track);if(ref)h.command(atEnd?'append':'enqueue',{tracks:[ref]});});
}

export function removeFromQueue(qIdx) {
  if (mobile) return command('remove', {index:qIdx});
  if (!Number.isInteger(qIdx) || qIdx < 0 || qIdx >= get(queue).length || qIdx === get(currentIndex)) return;
  return withSession(h=>{const entry=h.entryAt(qIdx);if(entry)h.command('remove',{entryIds:[entry]});});
}

/** Drop the entry at `fromIdx` before the one at `toIdx` (or last, past the end), in play order. */
export function reorderQueue(fromIdx, toIdx) {
  if (mobile) return command('move', {index:fromIdx, to:toIdx});
  const length=get(queue).length;
  if (![fromIdx,toIdx].every(Number.isInteger) || fromIdx < 0 || fromIdx >= length || toIdx < 0 || toIdx > length || fromIdx===toIdx) return;
  return withSession(h=>{
    const {order,current}=h.snapshot, moved=h.entryAt(fromIdx), target=h.entryAt(toIdx);
    const ahead=order.slice(0,target?order.indexOf(target):order.length).filter(id=>id!==moved);
    const at=order.indexOf(current);
    const after=ahead.at(-1);
    h.command('move',{entryId:moved,after:after&&order.indexOf(after)>at?after:null});
  });
}

export function clearUpcoming() {
  if (mobile) return command('clear');
  return withSession(h=>{
    const {order,current}=h.snapshot;
    const later=order.slice(order.indexOf(current)+1);
    if(later.length)h.command('remove',{entryIds:later});
  });
}

/** Keeps the queue and second of this account for the next visit. */
export function saveLastTrack() {
  if (mobile) return;
  engine?.sync();
  host?.persist();
}

export function closePlayer() {
  if (mobile) return command('close');
  preparation.reset();
  try{host?.close({forget:true});}catch{/* Unavailable storage cannot prevent closing the player. */}
  host=null; dismissed.length=0;
  engine?.stop();
  previewState.set(null);
  queue.set([]);
  currentIndex.set(-1);
  nativeQueueOrder.set({});
  playing.set(false);
  playbackState.set('');
  playbackProgress.set({ currentTime: 0, duration: 0 });
}

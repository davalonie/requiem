import test from 'node:test';
import assert from 'node:assert/strict';
import {get} from 'svelte/store';
import {setSession} from '../src/lib/api.js';
import * as player from '../src/lib/stores/playerStore.js';
import {seekKeydown} from '../src/lib/seekKeys.js';
import {readFileSync} from 'node:fs';
import {loadCore} from '../src/lib/playback/core.js';

player._setCoreForTest(await loadCore(readFileSync(new URL('../src/lib/playback/pkg/requiem_wasm_bg.wasm',import.meta.url))));

const values=new Map();
globalThis.localStorage={getItem:k=>values.get(k)??null,setItem:(k,v)=>values.set(k,v),removeItem:k=>values.delete(k),key:i=>[...values.keys()][i],get length(){return values.size;}};
globalThis.window={addEventListener(){}};
class Audio extends EventTarget {
  currentTime=0;duration=200;paused=true;ended=false;src='';
  play(){this.paused=false;return Promise.resolve();}
  pause(){this.paused=true;this.dispatchEvent(new Event('pause'));}
  removeAttribute(){this.src='';}
  load(){this.released=true;}
}
const song=id=>({id,title:id,artist:'Fixture',duration:200});
function setup() {
  globalThis.fetch=async()=>({ok:true,text:async()=>JSON.stringify({'subsonic-response':{status:'ok'}})});
  setSession({userId:'alice'});player.closePlayer();values.clear();
  player.queue.set([]);player.currentIndex.set(-1);player.shuffleOn.set(false);player.repeatMode.set('off');
  const audio=new Audio();player.initAudio(audio);return audio;
}
test('reordering upcoming songs keeps the playing one, its audio and its place; played songs stay put',()=>{
 const audio=setup();player.playQueue(['a','b','c','d'].map(song),1);
 player.reorderQueue(3,2);
 assert.equal(get(player.currentTrack).id,'b');assert.equal(audio.src,'/api/stream/b?variante=ligera');assert.equal(get(player.currentIndex),1);
 const order=()=>get(player.nativeQueueOrder).order.map(i=>get(player.queue)[i].id);
 assert.deepEqual(order(),['a','b','d','c']);
 // Core moves only what is still to play (#63): dragging a song already heard changes nothing.
 player.reorderQueue(0,4);
 assert.deepEqual(order(),['a','b','d','c']);assert.equal(get(player.currentTrack).id,'b');
 player.reorderQueue(2,4);assert.deepEqual(order(),['a','b','c','d']);
});
test('shuffle queue deletion/addition/reorder never produces stale indices or skips the added entry',()=>{
 setup();player.playQueue(['a','b','c','d'].map(song));player.toggleShuffle();
 player.removeFromQueue(1);player.addToQueue(song('e'));player.reorderQueue(2,1);
 const played=[get(player.currentTrack).id];
 for(let i=0;i<3;i++){player.next();assert.ok(get(player.currentTrack));played.push(get(player.currentTrack).id);}
 assert.equal(new Set(played).size,4);assert.deepEqual([...played].sort(),['a','c','d','e']);
});
test('late favourite response updates its original track, not a newly playing track',async()=>{
 setup();player.playQueue(['a','b'].map(song));
 let finish;globalThis.fetch=async(path)=>path.includes('/star?')?await new Promise(resolve=>finish=resolve):({ok:true,text:async()=>JSON.stringify({'subsonic-response':{status:'ok'}})});
 const pending=player.toggleLike();player.next();
 finish({ok:true,text:async()=>JSON.stringify({'subsonic-response':{status:'ok'}})});await pending;
 assert.equal(get(player.currentTrack).id,'b');assert.equal(get(player.currentTrack).starred,undefined);assert.ok(get(player.queue)[0].starred);
});
test('a delayed menu favourite action keeps its captured song after playback advances',async()=>{
 setup();const a=song('a');player.playQueue([a,song('b')]);player.next();
 await player.toggleTrackLike(a);
 assert.equal(get(player.currentTrack).starred,undefined);assert.ok(get(player.queue)[0].starred);
});
test('queue playback takes a snapshot and closing releases the HTTP source',()=>{
 const audio=setup();const tracks=['a','b'].map(song);player.playQueue(tracks);tracks.pop();
 assert.equal(get(player.queue).length,2);player.closePlayer();assert.equal(audio.src,'');assert.equal(audio.released,true);
});
/** The audio sounds from second `from` to `to`, a report per second, on a clock the test moves. */
function sound(audio,clock,from,to){
 for(let i=from;i<=to;i++){clock.now+=i===from?0:1000;audio.currentTime=i;audio.dispatchEvent(new Event(i===from?'playing':'timeupdate'));}
}
/** Steady time under the test's control; the time of day follows it. */
async function withClock(run){
 const steady=performance.now,wall=Date.now,clock={now:0,wall:wall()};
 Object.defineProperty(performance,'now',{value:()=>clock.now,configurable:true});Date.now=()=>clock.wall+clock.now;
 try{await run(clock);}finally{Object.defineProperty(performance,'now',{value:steady,configurable:true});Date.now=wall;}
}
const settle=()=>new Promise(resolve=>setImmediate(resolve));
const posted=async(run)=>{const bodies=[],scrobbles=[];
 globalThis.fetch=async(path,opts)=>{const url=String(path);
  if(url.includes('/api/listening/events'))bodies.push(JSON.parse(opts.body));
  if(url.includes('scrobble'))scrobbles.push(new URL(url,'http://x').searchParams.get('submission'));
  return {ok:true,status:202,text:async()=>JSON.stringify({'subsonic-response':{status:'ok'}})};};
 await run();await settle();return {bodies,scrobbles};};

test('a song heard to its half is sent once, with the time it began and the time really heard',()=>withClock(async clock=>{
 const audio=setup(),began=Math.floor((clock.wall)/1000);
 const {bodies,scrobbles}=await posted(async()=>{
  player.playQueue([song('a'),song('b')]);
  sound(audio,clock,0,60);audio.pause();
  clock.now+=600000; // Ten minutes in silence.
  audio.paused=false;sound(audio,clock,60,160);
 });
 assert.equal(bodies.length,1);
 assert.deepEqual({...bodies[0],id:null,track:{source:bodies[0].track.source,source_id:bodies[0].track.source_id,duration:bodies[0].track.duration}},
  {id:null,track:{source:'navidrome',source_id:'a',duration:200},started_at:began,listened_seconds:100});
 assert.match(bodies[0].id,/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
 assert.deepEqual(scrobbles,['false','true']);
 player.closePlayer();
}));
test('reopening the page goes on with the same listen, and one already sent is not sent again',()=>withClock(async clock=>{
 let audio=setup();
 const {bodies}=await posted(async()=>{
  player.playQueue([song('a')]);sound(audio,clock,0,70);
  for(let visit=0;visit<2;visit++){
   player.saveLastTrack();audio=new Audio();player.initAudio(audio);await settle();
   player.togglePlayPause();sound(audio,clock,70+visit*40,110+visit*40);
  }
 });
 assert.equal(bodies.length,1);assert.equal(bodies[0].listened_seconds,100);
 player.closePlayer();
}));
test('without room in the browser a listen is still sent, from memory',()=>withClock(async clock=>{
 const audio=setup(),write=localStorage.setItem;
 try{
  const {bodies}=await posted(async()=>{
   localStorage.setItem=(key,value)=>{if(key.includes(':event:'))throw new Error('quota');write(key,value);};
   player.playQueue([song('a')]);sound(audio,clock,0,100);
  });
  assert.equal(bodies.length,1);
 }finally{localStorage.setItem=write;}
 player.closePlayer();
}));
test('a single preview resets an earlier shuffle traversal',()=>{
 setup();player.playQueue(['a','b','c'].map(song));player.toggleShuffle();
 player.playPreviewTrack({...song('external'),_previewUrl:'/api/external/fixture'});player.next();
 assert.equal(get(player.currentIndex),0);assert.equal(get(player.currentTrack).id,'external');
});
test('unavailable browser storage cannot prevent closing the player',()=>{
 const audio=setup();player.playQueue([song('a')]);localStorage.removeItem=()=>{throw new Error('storage unavailable');};
 assert.doesNotThrow(()=>player.closePlayer());assert.equal(get(player.currentTrack),null);assert.equal(audio.src,'');
});

test('audition retains queue and position, pauses at ten seconds, and never records listens',()=>{
 const audio=setup();player.playQueue(['a','b','a'].map(song),1);audio.currentTime=37;
 const original=[...get(player.queue)];
 player.audition({...song('candidate'),_previewUrl:'/api/preview/abcdefghijk'});
 assert.deepEqual(get(player.queue),original);
 audio.dispatchEvent(new Event('loadedmetadata'));
 assert.equal(audio.currentTime,95);
 audio.dispatchEvent(new Event('play'));audio.dispatchEvent(new Event('playing'));
 for(let i=95;i<=200;i++){audio.currentTime=i;audio.dispatchEvent(new Event('timeupdate'));}
 assert.equal(audio.paused,true);
 assert.equal([...values.keys()].some(k=>k.includes(':event:')),false);
 player.stopPreview();audio.dispatchEvent(new Event('loadedmetadata'));
 assert.equal(audio.currentTime,37);assert.equal(get(player.currentTrack).id,'b');assert.equal(audio.paused,true);
 player.closePlayer();
});
test('cancelling a loading audition prevents delayed metadata from starting it',()=>{
 const audio=setup();player.playQueue([song('a')]);player.audition({...song('x'),_previewUrl:'/api/preview/abcdefghijk'});
 player.pausePreview();audio.dispatchEvent(new Event('loadedmetadata'));
 assert.equal(audio.paused,true);assert.equal(get(player.previewState).status,'paused');player.stopPreview();player.closePlayer();
});
test('rapid candidate changes and closing restore only the main queue',()=>{
 const audio=setup();player.playQueue([song('a'),song('b')]);
 player.audition({...song('x'),_previewUrl:'/api/preview/abcdefghijk'});
 player.audition({...song('y'),_previewUrl:'/api/preview/zyxwvutsrqp'});
 audio.dispatchEvent(new Event('loadedmetadata'));assert.equal(audio.src,'/api/preview/zyxwvutsrqp');
 player.stopPreview();audio.dispatchEvent(new Event('loadedmetadata'));assert.equal(audio.src,'/api/stream/a?variante=ligera');assert.equal(audio.paused,true);
 player.closePlayer();
});
test('play next precedes shuffled upcoming songs without restarting audio; undo is occurrence-specific',()=>{
 const audio=setup();player.playQueue(['a','b','c'].map(song));player.toggleShuffle();audio.currentTime=42;
 const token=player.playNext(song('b'));assert.equal(audio.currentTime,42);assert.equal(audio.src,'/api/stream/a?variante=ligera');
 assert.deepEqual(get(player.queue).map(t=>t.id),['a','b','b','c']);
 player.undoPlayNext(token);assert.deepEqual(get(player.queue).map(t=>t.id),['a','b','c']);
 player.playNext(song('next'));player.next();assert.equal(get(player.currentTrack).id,'next');player.closePlayer();
});

test('buffering does not consume the audible ten-second audition window',t=>{
 t.mock.timers.enable({apis:['setTimeout']});
 const audio=setup();player.playQueue([song('main')]);
 player.audition({...song('candidate'),_previewUrl:'/api/preview/abcdefghijk'});
 audio.dispatchEvent(new Event('loadedmetadata'));audio.dispatchEvent(new Event('playing'));
 t.mock.timers.tick(4000);audio.currentTime=99;audio.dispatchEvent(new Event('waiting'));
 t.mock.timers.tick(12000);assert.equal(audio.paused,false);
 audio.dispatchEvent(new Event('playing'));audio.currentTime=105;t.mock.timers.tick(6000);
 assert.equal(audio.paused,true);assert.equal(get(player.playbackTiming).waitingCount,1);
 player.stopPreview();player.closePlayer();
});

test('queue edits prepare the actual next external song; paused playback and auditions stop speculation',async()=>{
 const audio=setup(),calls=[];
 globalThis.fetch=async(path,opts)=>{if(path.endsWith('/prepare'))calls.push({path,signal:opts.signal});return {ok:true,text:async()=>JSON.stringify({state:'ready'})};};
 const external=id=>({...song(id),_previewUrl:`/api/preview/${id}`});
 player.playQueue([song('local'),external('abcdefghijk'),external('second_song')]);
 audio.dispatchEvent(new Event('playing'));await new Promise(resolve=>setImmediate(resolve));
 assert.equal(calls.at(-1).path,'/api/preview/abcdefghijk/prepare');
 player.playNext(external('third_song1'));await new Promise(resolve=>setImmediate(resolve));
 assert.equal(calls.at(-1).path,'/api/preview/third_song1/prepare');
 const count=calls.length;audio.pause();player.playNext(external('fourth_song'));assert.equal(calls.length,count);
 player.audition(external('preview_one'));audio.dispatchEvent(new Event('loadedmetadata'));audio.dispatchEvent(new Event('playing'));
 assert.equal(calls.length,count);player.closePlayer();
});

test('shuffle repeat prepares the same wraparound song that next will play',async()=>{
 const audio=setup(),calls=[];
 globalThis.fetch=async(path)=>{if(path.endsWith('/prepare'))calls.push(path);return {ok:true,text:async()=>JSON.stringify({state:'ready'})};};
 const external=id=>({...song(id),_previewUrl:`/api/preview/${id}`});
 player.playQueue([external('abcdefghijk'),external('second_song')]);player.toggleShuffle();player.next();
 player.toggleRepeat();player.toggleRepeat();assert.equal(get(player.repeatMode),'all');audio.dispatchEvent(new Event('playing'));await new Promise(resolve=>setImmediate(resolve));
 assert.equal(calls.at(-1),'/api/preview/abcdefghijk/prepare');
 player.next();assert.equal(get(player.currentTrack).id,'abcdefghijk');player.closePlayer();
});

test('a lost connection mid-song resumes from the same second, a bounded number of times',async()=>{
 const audio=setup();player._setRecoveryDelaysForTest([0,0]);
 try {
  player.playQueue([song('a')]);audio.paused=false;
  const tick=()=>new Promise(resolve=>setTimeout(resolve,5));
  for(const attempt of [1,2]){
   audio.currentTime=95;audio.error={code:2};audio.src='';
   audio.dispatchEvent(new Event('error'));
   assert.equal(get(player.playbackState),'loading');
   await tick();
   assert.equal(audio.src,'/api/stream/a?variante=ligera',`attempt ${attempt} reloads the same song`);
   audio.currentTime=0;audio.dispatchEvent(new Event('loadedmetadata'));
   assert.equal(audio.currentTime,95,'and continues where it stopped');
  }
  audio.error={code:2};audio.dispatchEvent(new Event('error'));
  assert.equal(get(player.playbackState),'offline');assert.equal(get(player.playing),false);
 } finally {player._setRecoveryDelaysForTest([1500,4000]);}
});
test('pausing during a pending reconnection is respected and unavailable songs are not retried',async()=>{
 const audio=setup();player._setRecoveryDelaysForTest([20,20]);
 try {
  player.playQueue([song('a')]);audio.paused=false;audio.currentTime=40;audio.error={code:2};
  audio.dispatchEvent(new Event('error'));
  let plays=0;audio.play=()=>{plays++;return Promise.resolve();};
  audio.pause();
  await new Promise(resolve=>setTimeout(resolve,40));
  assert.equal(plays,0);
  player.playQueue([song('b')]);audio.paused=false;audio.error={code:4};
  audio.dispatchEvent(new Event('error'));
  assert.equal(audio.src,'/api/stream/b?variante=original','the light copy may be the only one missing');
  audio.dispatchEvent(new Event('error'));
  assert.equal(get(player.playbackState),'error');
  const last=audio.src;await new Promise(resolve=>setTimeout(resolve,50));assert.equal(audio.src,last,'nothing else is asked');
 } finally {player._setRecoveryDelaysForTest([1500,4000]);}
});
test('held arrow keys on the progress bar add up their jumps before the next timeupdate, and pause stays',()=>{
 const audio=setup();player.playQueue([song('a')]);audio.pause();audio.currentTime=60;
 player.playbackProgress.set({currentTime:60,duration:200});
 const press=key=>seekKeydown({key,preventDefault(){}},get(player.playbackProgress),player.seekFraction);
 press('ArrowRight');press('ArrowRight');press('ArrowRight');
 assert.equal(audio.currentTime,75);assert.equal(get(player.playbackProgress).currentTime,75);assert.equal(audio.paused,true);
 press('Home');press('ArrowLeft');assert.equal(audio.currentTime,0);
});
test('tapping a queued entry plays that position, even when the song is queued twice, and keeps the order',()=>{
 const audio=setup();const tracks=[song('a'),song('b'),song('a'),song('c')];player.playQueue(tracks,0);
 player.jumpTo(2);
 assert.equal(get(player.currentIndex),2);assert.equal(audio.src,'/api/stream/a?variante=ligera');assert.equal(audio.paused,false);
 assert.deepEqual(get(player.queue).map(t=>t.id),['a','b','a','c']);
 player.prev();assert.equal(get(player.currentIndex),1);assert.equal(get(player.currentTrack).id,'b');
 player.jumpTo(1);player.jumpTo(9);player.jumpTo(-1);player.jumpTo('2');assert.equal(get(player.currentIndex),1);
});
test('with shuffle on, a tapped entry continues the shuffle order from its own place',()=>{
 setup();player.playQueue(['a','b','c','d','e'].map(song),0);player.toggleShuffle();
 const order=[get(player.currentIndex)];for(let i=0;i<4;i++){player.next();order.push(get(player.currentIndex));}
 player.jumpTo(order[2]);player.prev();assert.equal(get(player.currentIndex),order[1]);
 player.next();player.next();assert.equal(get(player.currentIndex),order[3]);
});
test('losing the network stops at the same place instead of running through the queue',async()=>{
 const handlers={};window.addEventListener=(name,fn)=>{handlers[name]=fn;};
 const audio=setup();window.addEventListener=()=>{};
 player._setRecoveryDelaysForTest([]);
 try{
  player.playQueue(['a','b','c'].map(song));audio.dispatchEvent(new Event('loadedmetadata'));audio.dispatchEvent(new Event('playing'));
  audio.currentTime=42;audio.dispatchEvent(new Event('timeupdate'));
  handlers.offline();
  assert.equal(get(player.currentTrack).id,'a');assert.equal(audio.paused,false,'what is loaded goes on');
  audio.error={code:2};audio.dispatchEvent(new Event('error'));
  assert.equal(get(player.currentTrack).id,'a');assert.equal(get(player.playbackState),'offline');
  assert.equal(get(player.playing),false,'the button offers Play, although no pause event came');
  handlers.online();audio.paused=true;player.togglePlayPause();
  assert.equal(audio.src,'/api/stream/a?variante=ligera');audio.dispatchEvent(new Event('loadedmetadata'));
  assert.equal(audio.currentTime,42);
 }finally{player._setRecoveryDelaysForTest([1500,4000]);player.closePlayer();}
});

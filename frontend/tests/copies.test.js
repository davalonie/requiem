import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {loadCore,newCopies} from '../src/lib/playback/core.js';
import {connection,createCopies,createSavingPreparation,dataSaver,setDataSaver} from '../src/lib/playback/copies.js';
import {createAudioEngine} from '../src/lib/playback/audioEngine.js';

await loadCore(readFileSync(new URL('../src/lib/playback/pkg/requiem_wasm_bg.wasm',import.meta.url)));
globalThis.localStorage??={getItem:()=>null,setItem(){},removeItem(){}};
const WIFI={online:true,metered:false,poor:false},MOBILE={...WIFI,metered:true};

test('the shared choices give the same copy here as in the apps',()=>{
 const cases=JSON.parse(readFileSync(new URL('../../tests/contracts/offline/choices.json',import.meta.url)));
 assert.ok(cases.length>=12);
 for(const c of cases)assert.deepEqual(JSON.parse(newCopies().choose(JSON.stringify(c.request),0)),c.choice,c.note);
});
test('a change of network applies from the next song, never in the middle of one',()=>{
 let net=WIFI;const copies=createCopies(newCopies(),'alice',{network:()=>net,now:()=>0});
 assert.equal(copies.url('a'),'/api/stream/a?variante=ligera');
 net=MOBILE;
 assert.equal(copies.url('a',true),'/api/stream/a?variante=ligera');
 assert.equal(copies.url('b'),'/api/stream/b?variante=ahorro');
 assert.equal(copies.saving(),true);
 net=WIFI;assert.equal(copies.saving(),false);
 setDataSaver('siempre');assert.equal(copies.url('c'),'/api/stream/c?variante=ahorro');
 setDataSaver('nonsense');setDataSaver('datos');
});
test('a browser without Opus never asks for the saving copy',()=>{
 const audio={canPlayType:type=>type.includes('opus')?'':'probably'};
 const copies=createCopies(newCopies(),'alice',{network:()=>MOBILE,audio,now:()=>0});
 assert.equal(copies.url('a'),'/api/stream/a?variante=ligera');assert.equal(copies.saving(),false);
});
test('what the browser says of its connection',()=>{
 assert.deepEqual(connection({}),WIFI);
 assert.equal(connection({connection:{type:'cellular'}}).metered,true);
 assert.equal(connection({connection:{saveData:true}}).metered,true);
 assert.equal(connection({connection:{downlink:.1}}).poor,true);
 assert.equal(connection({connection:{downlink:10,type:'wifi'}}).poor,false);
});

class Audio extends EventTarget {
 currentTime=0;duration=200;paused=true;ended=false;src='';error=null;
 play(){this.paused=false;return Promise.resolve();}
 pause(){this.paused=true;}
 load(){} removeAttribute(){}
 fire(name){this.dispatchEvent(new Event(name));}
 fail(code){this.error={code};this.fire('error');}
}
test('a copy the server cannot start with gives way to the next, and a started song never changes copy',()=>{
 const audio=new Audio(),reports=[];let failed=0;
 const copies=createCopies(newCopies(),'alice',{network:()=>MOBILE,now:()=>0});
 const engine=createAudioEngine(audio,{sourceUrl:(t,resumed)=>copies.url(t.id,resumed),otherUrl:(t,url)=>copies.other(t.id,url),
  report:e=>reports.push(e.type),onFailed:()=>failed++});
 engine.load({loadId:'l1',track:{id:'a'},positionMs:30000,play:true});
 assert.equal(audio.src,'/api/stream/a?variante=ahorro');
 audio.fail(4);assert.equal(audio.src,'/api/stream/a?variante=ligera');
 audio.fire('loadedmetadata');assert.equal(audio.currentTime,30,'at the same second');
 assert.equal(failed,0);assert.deepEqual(reports,['ready']);
 audio.fail(3);assert.equal(failed,1);assert.equal(audio.src,'/api/stream/a?variante=ligera');
 // Every copy fails: the song itself is the problem, and it is told once.
 engine.load({loadId:'l2',track:{id:'gone'},positionMs:0,play:true});
 const asked=[];for(let i=0;i<4&&failed===1;i++){asked.push(audio.src.split('=')[1]);audio.fail(4);}
 assert.deepEqual(asked,['ahorro','ligera','original']);assert.equal(failed,2);
});
test('only the refusal of the browser to play by itself asks the person to press Play',async()=>{
 for(const [name,times] of [['NotSupportedError',0],['AbortError',0],['NotAllowedError',1]]){
  const audio=new Audio();let blocked=0;
  audio.play=()=>Promise.reject(Object.assign(new Error(name),{name}));
  createAudioEngine(audio,{sourceUrl:t=>t.id,report(){},onAutoplayBlocked:()=>blocked++})
   .load({loadId:'l1',track:{id:'a'},positionMs:0,play:true});
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(blocked,times,name);
 }
});
test('the next songs are prepared once per set, and a refusal stays quiet',async()=>{
 const asked=[];const prepare=createSavingPreparation(async ids=>{asked.push(ids);throw new Error('busy');});
 prepare(['a','b']);prepare(['a','b']);prepare([]);prepare(['b','c']);
 await new Promise(resolve=>setImmediate(resolve));
 assert.deepEqual(asked,[['a','b'],['b','c']]);
});

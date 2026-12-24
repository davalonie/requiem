import test from 'node:test';
import assert from 'node:assert/strict';
import {setSession} from '../src/lib/api.js';
import {readFileSync} from 'node:fs';
import {delivery,retainListen,flushListens,rejectedListens} from '../src/lib/listenDelivery.js';
import {sessionClock} from '../src/lib/playback/clock.js';
function storage(){
 const values=new Map();
 globalThis.localStorage={getItem:k=>values.get(k)??null,setItem:(k,v)=>values.set(k,v),removeItem:k=>values.delete(k),key:i=>[...values.keys()][i],get length(){return values.size;}};
 setSession({userId:'alice'});return values;
}
const response=(status,detail)=>({ok:status<400,status,text:async()=>JSON.stringify({detail})});
test('the single queue of older builds is no longer read, sent or touched',async()=>{
 const values=storage();const old=JSON.stringify([{id:'first'}]);values.set('music:listens:alice',old);values.set('music:listens:alice:rejected','[{"id":"x"}]');
 let sent=0;globalThis.fetch=async()=>{sent++;return response(202);};
 assert.equal(retainListen('alice',{id:'new'}),true);await flushListens();await new Promise(resolve=>setImmediate(resolve));
 assert.equal(sent,1);assert.equal(values.get('music:listens:alice'),old);assert.equal(rejectedListens(),0);
});
test('a listen kept while offline is sent once after reconnecting, for its own account',async()=>{
 const values=storage();const bodies=[],owners=[];
 globalThis.fetch=async()=>{throw new TypeError('offline');};
 assert.equal(retainListen('alice',{id:'e1',started_at:5}),true);await new Promise(resolve=>setImmediate(resolve));
 assert.equal(values.has('music:listens:alice:event:e1'),true);
 globalThis.fetch=async(path,opts)=>{bodies.push(JSON.parse(opts.body));owners.push(opts.headers['X-Music-Owner']);return response(202);};
 await flushListens();await flushListens();
 assert.deepEqual(bodies,[{id:'e1',started_at:5}]);assert.deepEqual(owners,['alice']);
 assert.equal(values.has('music:listens:alice:event:e1'),false);
 assert.equal(retainListen('bob',{id:'e2'}),false);
});
test('account mismatch and temporary upstream failures retain the pending event',async()=>{
 const values=storage();values.set('music:listens:alice:event:one',JSON.stringify({id:'one'}));
 for(const [code,detail] of [[409,'account changed; reload before retrying'],[401,'expired'],[502,'unavailable']]){
  globalThis.fetch=async()=>response(code,detail);await flushListens();
  assert.equal(values.has('music:listens:alice:event:one'),true);assert.equal(rejectedListens(),0);
 }
});
test('only invalid payloads or explicit event conflicts are quarantined without blocking newer events',async()=>{
 const values=storage();values.set('music:listens:alice:event:bad',JSON.stringify({id:'bad'}));values.set('music:listens:alice:event:good',JSON.stringify({id:'good'}));
 globalThis.fetch=async(path,opts)=>JSON.parse(opts.body).id==='bad'?response(409,'event id already used with different content'):response(202);
 await flushListens();assert.equal(rejectedListens(),1);assert.equal(values.has('music:listens:alice:event:good'),false);
});
test('every answer of the server means the same here and in Requiem Core',()=>{
 const cases=JSON.parse(readFileSync(new URL('../../tests/contracts/listens/delivery.json',import.meta.url)));
 assert.ok(cases.length>=8);
 for(const c of cases)assert.equal(delivery(c.status??undefined,c.detail),c.delivery,c.note);
});
test('a lost answer sends the very same play again, and a repeated decision does not replace it',async()=>{
 const values=storage();const bodies=[];let lose=true;
 globalThis.fetch=async(path,opts)=>{bodies.push(opts.body);if(lose)throw new TypeError('connection lost');return response(202);};
 assert.equal(retainListen('alice',{id:'e1',listened_seconds:100}),true);await new Promise(resolve=>setImmediate(resolve));
 assert.equal(retainListen('alice',{id:'e1',listened_seconds:101}),true);await new Promise(resolve=>setImmediate(resolve));
 lose=false;await flushListens();
 assert.equal(new Set(bodies).size,1);assert.equal(JSON.parse(bodies.at(-1)).listened_seconds,100);
 assert.equal([...values.keys()].some(k=>k.includes(':event:')),false);
});
test('a listen kept in memory is saved when there is room, and waits for its own account',async()=>{
 const values=storage();const write=localStorage.setItem;const sent=[];
 globalThis.fetch=async()=>{throw new TypeError('offline');};
 localStorage.setItem=(k,v)=>{if(k.includes(':event:'))throw new Error('quota');write(k,v);};
 assert.equal(retainListen('alice',{id:'m1'}),false);await new Promise(resolve=>setImmediate(resolve));
 setSession({userId:'bob'});
 globalThis.fetch=async(path,opts)=>{sent.push(opts.headers['X-Music-Owner']);return response(202);};
 await flushListens();assert.deepEqual(sent,[]);
 localStorage.setItem=write;globalThis.fetch=async()=>{throw new TypeError('offline');};
 await flushListens();assert.equal(values.has('music:listens:alice:event:m1'),true);
 setSession({userId:'alice'});
 globalThis.fetch=async(path,opts)=>{sent.push(opts.headers['X-Music-Owner']);return response(202);};
 await flushListens();assert.deepEqual(sent,['alice']);assert.equal([...values.keys()].some(k=>k.includes(':event:')),false);
});
test('the session clock follows a computer that slept and ignores a time set back',()=>{
 let wall=1_000_000,steady=0;const clock=sessionClock(()=>wall,()=>steady);
 steady+=1000;wall+=1000;assert.equal(clock(),1_001_000);
 wall-=600_000;assert.equal(clock(),1_001_000);
 steady+=5000;wall+=5000;assert.equal(clock(),1_006_000);
 wall+=600_000+3_600_000;assert.equal(clock(),1_006_000+3_600_000);
});
// Last: its request never ends.
test('another tab writing its own event while this one keeps a listen loses neither',async()=>{
 const values=storage();const write=localStorage.setItem;
 localStorage.setItem=(k,v)=>{if(k==='music:listens:alice:event:mine')values.set('music:listens:alice:event:other',JSON.stringify({id:'other'}));write(k,v);};
 globalThis.fetch=()=>new Promise(()=>{});
 assert.equal(retainListen('alice',{id:'mine'}),true);
 assert.equal(values.has('music:listens:alice:event:other'),true);assert.equal(values.has('music:listens:alice:event:mine'),true);
});

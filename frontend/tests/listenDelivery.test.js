import test from 'node:test';
import assert from 'node:assert/strict';
import {setSession} from '../src/lib/api.js';
import {retainListen,flushListens,rejectedListens} from '../src/lib/listenDelivery.js';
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
test('another tab writing its own event while this one keeps a listen loses neither',async()=>{
 const values=storage();const write=localStorage.setItem;
 localStorage.setItem=(k,v)=>{if(k==='music:listens:alice:event:mine')values.set('music:listens:alice:event:other',JSON.stringify({id:'other'}));write(k,v);};
 globalThis.fetch=()=>new Promise(()=>{});
 assert.equal(retainListen('alice',{id:'mine'}),true);
 assert.equal(values.has('music:listens:alice:event:other'),true);assert.equal(values.has('music:listens:alice:event:mine'),true);
});

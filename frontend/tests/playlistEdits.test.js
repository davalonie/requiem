import test from 'node:test';
import assert from 'node:assert/strict';
import {retryStale,uniqueAdditions,watchList} from '../src/lib/playlistEdits.js';
test('append deduplicates existing and selected without changing order',()=>{
  assert.deepEqual(uniqueAdditions(['a'],['c','a','b','c']),{added:['c','b'],duplicates:2});
});
test('mixed references keep distinct providers and metadata',()=>{
  const local={source:'navidrome',source_id:'x',title:'Local'};
  const external={source:'youtube',source_id:'x',title:'External'};
  assert.deepEqual(uniqueAdditions([local],[local,external],t=>`${t.source}:${t.source_id}`),{added:[external],duplicates:1});
});
test('a change is made again on the list somebody else has just saved',async()=>{
  const stale=Object.assign(new Error('stale'),{status:409});
  let calls=0;
  assert.equal(await retryStale(async()=>{if(++calls<3)throw stale;return 'saved';}),'saved');
  assert.equal(calls,3);
  calls=0;
  await assert.rejects(retryStale(async()=>{calls++;throw stale;}),stale);
  assert.equal(calls,4,'it gives up');
  calls=0;
  await assert.rejects(retryStale(async()=>{calls++;throw new Error('network');}),/network/);
  assert.equal(calls,1,'only a stale list is worth another try');
});
test('an open list is looked at only while the page is in sight',t=>{
  t.mock.timers.enable({apis:['setInterval']});
  const page=Object.assign(new EventTarget(),{visibilityState:'visible'});
  let looks=0;
  const stop=watchList(()=>looks++,1000,page);
  t.mock.timers.tick(2000);
  assert.equal(looks,2);
  page.visibilityState='hidden';t.mock.timers.tick(3000);
  assert.equal(looks,2);
  page.visibilityState='visible';page.dispatchEvent(new Event('visibilitychange'));
  assert.equal(looks,3);
  stop();t.mock.timers.tick(5000);page.dispatchEvent(new Event('visibilitychange'));
  assert.equal(looks,3);
});

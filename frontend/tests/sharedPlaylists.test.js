import test from 'node:test';
import assert from 'node:assert/strict';
import {withSong} from '../src/lib/saveSong.js';
import {entryTrack} from '../src/lib/homelab.js';
import {moveDownload} from '../src/lib/sharedDownloads.js';

const ref=(source_id,source='navidrome')=>({source,source_id,title:source_id,artist:'A',album:''});
const list={id:'new',name:'Coche',items:[{id:'e1',track:ref('s1')},{id:'e2',track:ref('s2'),pending:true},{id:'e3',track:ref('s1','youtube')}]};

test('the save sheet adds a library song once and takes out only that one',()=>{
  assert.equal(withSong(list,ref('s1'),true),list);
  assert.equal(withSong(list,ref('s9'),false),list);
  assert.deepEqual(withSong(list,ref('s9'),true).items.map(i=>i.track.source_id),['s1','s2','s1','s9']);
  assert.deepEqual(withSong(list,ref('s1'),false).items.map(i=>i.id),['e2','e3']);
});
test('a song on its way is marked, and only it',()=>{
  assert.deepEqual(list.items.map(i=>entryTrack(i)._pending),[undefined,true,undefined]);
});
test('the phone keeps a playlist downloaded when it becomes a shared one',async()=>{
  const did=[],phone=(rows,pin=async o=>{did.push(['pin',o.kind,o.id,o.tracks.length]);return {};})=>
    ({mobile:{downloads:async()=>({rows}),pin,unpin:async o=>{did.push(['unpin',o.key]);}}});
  await moveDownload('old',list,phone([{key:'album:old'}]));
  assert.deepEqual(did,[]);
  await moveDownload('old',list,phone([{key:'playlist:old'}]));
  assert.deepEqual(did,[['pin','mixed','new',2],['unpin','playlist:old']]);
  did.length=0;
  await moveDownload('old',list,phone([{key:'playlist:old'}],async()=>{throw new Error('disk');}));
  assert.deepEqual(did,[],'the old copy stays when the new one fails');
});
test('and so does the computer',async()=>{
  const did=[],kept={state:{subscribe:tell=>{tell({rows:[{key:'playlist:old'}]});return ()=>{};}},
    keep:async o=>did.push([o.kind,o.id,o.songs.length]),remove:async key=>did.push(key)};
  await moveDownload('old',list,{desktop:{kept}});
  assert.deepEqual(did,[['mixed','new',2],'playlist:old']);
});

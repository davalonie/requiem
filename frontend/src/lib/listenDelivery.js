import { call } from './api.js';
import { accountKey } from './homelab.js';
let flushing=false;
// One key per account and event: tabs never rewrite each other's queue. (The single array of older builds is
// no longer read.)
const key=owner=>`music:listens:${owner}`;
const pendingPrefix=owner=>key(owner)+':event:';
const rejectedPrefix=owner=>key(owner)+':rejected-event:';
// Listens the browser had no room for, by storage key: they are sent from here, and saved when there is room.
const unsaved=new Map();
const UNSAVED_LIMIT=200;

function entries(prefix) {
  const result=[];
  for(let i=0;i<localStorage.length;i++) {
    const name=localStorage.key(i);
    if(name?.startsWith(prefix)) {
      const raw=localStorage.getItem(name);
      if(raw!==null) result.push([name,JSON.parse(raw)]);
    }
  }
  return result;
}
/** The first version of an id stays: Core may repeat a decision after a restart, and it is the same play. */
function storeEvent(name,event) {
  if(localStorage.getItem(name)===null) localStorage.setItem(name,JSON.stringify(event));
}
function saveUnsaved() {
  for(const [name,event] of unsaved) {
    try {storeEvent(name,event);unsaved.delete(name);} catch {return;}
  }
}
function waiting(prefix) {
  let saved=[];
  try {saved=entries(prefix);} catch { /* Storage switched off: only what is in memory. */ }
  return [...saved,...[...unsaved].filter(([name])=>name.startsWith(prefix))];
}
export function rejectedListens(owner=accountKey()) {
  try {
    return entries(rejectedPrefix(owner)).length;
  } catch {return 0;}
}
/** Keeps a listen until the server confirms it. False: it is not on the device's storage (only in memory, or not at all). */
export function retainListen(owner, event) {
  if (!owner || owner!==accountKey() || typeof event?.id!=='string' || !event.id) return false;
  const name=pendingPrefix(owner)+event.id;
  let saved=false;
  try {
    if (entries(pendingPrefix(owner)).length<500) {storeEvent(name,event);saved=true;}
  } catch { /* Full or switched off. */ }
  if (!saved && unsaved.size<UNSAVED_LIMIT && !unsaved.has(name)) unsaved.set(name,event);
  void flushListens(); return saved;
}
/** What an answer means for a listen; the same table as Requiem Core (tests/contracts/listens). */
export function delivery(status, detail) {
  if (status>=200 && status<300) return 'confirmed';
  if (status===422 || (status===409 && detail==='event id already used with different content')) return 'refused';
  return 'later';
}
export async function flushListens() {
  const owner=accountKey();
  if (!owner || flushing) return;
  flushing=true;
  try {
    saveUnsaved();
    for (const [name,event] of waiting(pendingPrefix(owner)).slice(0,25)) {
      if (owner!==accountKey()) break;
      const controller=new AbortController();
      const timer=setTimeout(()=>controller.abort(),15000);
      try {
        await call('/api/listening/events', {method:'POST',headers:{'X-Music-Owner':owner},body:JSON.stringify(event),signal:controller.signal});
      } catch(error) {
        if (delivery(error.status,error.detail)!=='refused') throw error;
        const prefix=rejectedPrefix(owner);
        localStorage.setItem(prefix+event.id,JSON.stringify({event,status:error.status}));
        for(const [old] of entries(prefix).slice(0,-500)) localStorage.removeItem(old);
      } finally {clearTimeout(timer);}
      // Never rewrite an entire queue: another tab may append while we await.
      unsaved.delete(name);
      try {localStorage.removeItem(name);} catch { /* It was only in memory. */ }
    }
  } catch { /* Preserve exact UUID/payload for reconnect and storage recovery. */ }
  finally {flushing=false;}
}
if (typeof window!=='undefined') {
  window.addEventListener('online',()=>void flushListens());
  setInterval(()=>void flushListens(),30000);
}

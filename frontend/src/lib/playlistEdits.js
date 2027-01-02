import {call,library} from './api.js';
export function uniqueAdditions(existing,incoming,key=x=>x){
  const seen=new Set(existing.map(key)), added=[];
  for(const item of incoming){const id=key(item);if(!seen.has(id)){seen.add(id);added.push(item);}}
  return {added,duplicates:incoming.length-added.length};
}
/** Runs `work` again while the server answers that somebody else changed the list (409). */
export async function retryStale(work,times=4){
  for(let left=times;;left--){
    try{return await work();}catch(e){if(e.status!==409||left<=1)throw e;}
  }
}
/** Calls `look` every `every` ms while the page is in sight, and when it comes back. Returns how to stop. */
export function watchList(look,every=10_000,page=globalThis.document){
  const visible=()=>{if(page.visibilityState!=='hidden')look();};
  const timer=setInterval(visible,every);
  page.addEventListener('visibilitychange',visible);
  return ()=>{clearInterval(timer);page.removeEventListener('visibilitychange',visible);};
}
export const replaceLocal=(id,expected,songs)=>call(`/api/playlists/${encodeURIComponent(id)}/edit`,{method:'POST',body:JSON.stringify({expected,songs})});
export async function appendLocal(id,ids){
  const p=(await library('getPlaylist',{id})).playlist;
  const existing=(p.entry||[]).map(s=>s.id), result=uniqueAdditions(existing,ids);
  if(result.added.length)await replaceLocal(id,existing,[...existing,...result.added]);
  return {added:result.added.length,duplicates:result.duplicates};
}

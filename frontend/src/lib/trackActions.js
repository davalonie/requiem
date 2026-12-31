import {desktop,mobile} from './native.js';
import {tr} from './i18n.js';
import {call,library as libApi,saveSongFile,artSize} from './api.js';
import {toQueueTrack,fromQueueTrack,artUrl} from './homelab.js';
import {showContextMenu} from './stores/contextMenuStore.js';
import {showPlaylistPicker} from './stores/playlistPickerStore.js';
import {saveSheet} from './saveSong.js';
// On the phone every «Añadir a una playlist» opens the app's one sheet (AddToPlaylistSheet): several playlists and
// favourites at once, create, and a YouTube song downloaded first. The desktop keeps its picker.
export const addToPlaylist=(song,track=fromQueueTrack(song))=>mobile?saveSheet.set(song):showPlaylistPicker([track]);
import {playQueue,playNext,undoPlayNext,addToQueue,isPreview,trackArtUrl,songDownloads,serverDownloads} from './stores/playerStore.js';
import {askedDownload} from './stores/downloadDialogStore.js';
import {downloadRow} from './jobs.js';
import {get} from 'svelte/store';
import {showToast} from './stores/toastStore.js';
import {queuedNotice} from './queueNotice.js';
import {playRadio,stopSuggesting} from './recommend.js';

const say=(e)=>showToast(e.message,'error');
const changed=()=>window.dispatchEvent(new Event('music-preferences'));

// One song menu everywhere: the song it applies to, favourite, inline rating, queue, playlist
// and download, followed by whatever the screen adds (remove from this list, select, delete...).
// `song` is a queue-shaped song (library song or external reference).
/** The web gives the file to the browser. The computer app keeps the song in its own folder. */
export const downloadItem=song=>desktop?keepSong(song)
  :{label:tr('track.downloadFile'),icon:'ph ph-download-simple',action:()=>saveSongFile(song.id,song.title||tr('track.fileName'))};

export async function songMenu(anchor,song,{extra=[],onChange=null,download=true}={}){
  const external=isPreview(song)||(song._musicTrack&&song._musicTrack.source!=='navidrome');
  const track=fromQueueTrack(song);
  const header={title:song.title||track.title,subtitle:song.artist||track.artist,art:external?artUrl(song._previewThumb||track,artSize(40,96)):trackArtUrl(song,artSize(40,96))};
  const playSoon=()=>{const token=playNext(song);if(mobile)return void queuedNotice(token,song,'next');showToast(tr('search.playsNext'),'info',()=>undoPlayNext(token));};
  const queue=[
    ...(mobile?[{label:tr('track.play'),icon:'ph ph-play',action:()=>playQueue([song])}]:[]),
    {label:tr('track.playNext'),icon:'ph ph-queue',action:playSoon},
    ...(mobile ? [{label:tr('queue.add'),icon:'ph ph-list-plus',action:()=>queueWithUndo(false)}] : []),
    {label:tr('track.addEnd'),icon:'ph ph-list-plus',action:()=>queueWithUndo(true)},
    {label:tr('track.addPlaylist'),icon:'ph ph-plus-circle',action:()=>addToPlaylist(song,track)},
  ];
  // The radio of this song, and not having it or its artist suggested (#87).
  // Each artist of the song when they are known one by one, or the credit as written.
  const named=(song.artists||[]).map(a=>a?.name).filter(Boolean).slice(0,4);
  const artists=named.length?named:[track.artist].filter(Boolean);
  const suggestions=[
    {label:tr('track.radio'),icon:'ph ph-radio',micon:'radio',action:()=>playRadio({track},track.title,song)},
    {label:tr('track.block'),icon:'ph ph-prohibit',micon:'block',action:()=>showContextMenu(anchor,[
      {label:tr('track.blockSong'),icon:'ph ph-music-note',micon:'music_note',action:()=>stopSuggesting({track},track.title)},
      ...artists.map(artist=>({label:tr('track.blockArtist',{name:artist}),icon:'ph ph-user',micon:'person',action:()=>stopSuggesting({artist},artist)})),
    ],header)},
  ];
  function queueWithUndo(atEnd) {
    const entry=addToQueue(song,atEnd);
    if(mobile)return void queuedNotice(entry,song,atEnd?'end':'add');
    showToast(tr(atEnd?'track.addedEnd':'track.added'),'info',mobile?()=>undoPlayNext(entry):null);
  }
  // A song from outside the library: on the desktop the bottom sheet, as SongMenuSheet did in the app; on the
  // phone the same pop-up as a song of a playlist (the user's choice), with its favourite and stars kept apart.
  if(external){
    let saved={track,favorite:false,rating:0},known=true;
    try{
      const preferences=(await call('/api/track-preferences')).items;
      saved=preferences.find(p=>p.track.source===track.source&&p.track.source_id===track.source_id)||saved;
    }catch(e){if(!mobile)return say(e);known=false;}
    const update=async change=>{
      try{saved={...saved,...change};await call('/api/track-preferences',{method:'PUT',body:JSON.stringify(saved)});changed();onChange?.();}
      catch(e){say(e);throw e;}
    };
    const favourite=()=>update({favorite:!saved.favorite}).then(()=>showToast(tr(saved.favorite?'track.favourited':'track.unfavourited'))).catch(()=>{});
    if(mobile){
      // Without the saved preferences (no connection) favourite and stars are left out rather than guessed.
      return showContextMenu(anchor,[
        {label:tr('track.playNext'),action:playSoon},
        ...(known?[{type:'rating',value:saved.rating||0,onRate:rating=>update({rating})}]:[]),
        {label:tr('track.play'),micon:'play_arrow',action:()=>playQueue([song])},
        {label:tr('queue.add'),micon:'queue_music',action:()=>queueWithUndo(false)},
        {label:tr('track.addEnd'),micon:'playlist_play',action:()=>queueWithUndo(true)},
        {label:tr('track.addAPlaylist'),micon:'playlist_add',action:()=>addToPlaylist(song,track)},
        ...(known?[{label:tr(saved.favorite?'track.unfavourite':'track.favourite'),micon:saved.favorite?'heart_broken':'favorite',action:favourite}]:[]),
        ...libraryDownload(song,track),
        ...suggestions,
        ...extra],header);
    }
    return showContextMenu(anchor,[
      {label:tr(saved.favorite?'track.unfavourite':'track.favourite'),icon:saved.favorite?'ph-fill ph-heart':'ph ph-heart',active:saved.favorite,
        action:favourite},
      {type:'rating',value:saved.rating||0,onRate:rating=>update({rating})},
      ...queue,...libraryDownload(song,track),...suggestions,...extra],header,{sheet:true});
  }
  const starred=!!song.starred;
  const favourite=()=>libApi(starred?'unstar':'star',{id:song.id}).then(()=>{song.starred=starred?undefined:new Date().toISOString();changed();onChange?.();showToast(tr(starred?'track.unfavourited':'track.favourited'));}).catch(say);
  const rating={type:'rating',value:song.userRating||0,onRate:async rating=>{
    try{await libApi('setRating',{id:song.id,rating});song.userRating=rating||undefined;onChange?.();}catch(e){say(e);throw e;}}};
  // On the phone, the menu of a song row in the app (SongRow): the same entries, order and icons.
  if(mobile){
    return showContextMenu(anchor,[
      {label:tr('track.playNext'),action:playSoon},
      rating,
      {label:tr('track.play'),micon:'play_arrow',action:()=>playQueue([song])},
      {label:tr('queue.add'),micon:'queue_music',action:()=>queueWithUndo(false)},
      {label:tr('track.addEnd'),micon:'playlist_play',action:()=>queueWithUndo(true)},
      {label:tr('track.addAPlaylist'),micon:'playlist_add',action:()=>addToPlaylist(song,track)},
      {label:tr(starred?'track.unfavourite':'track.favourite'),micon:starred?'heart_broken':'favorite',action:favourite},
      ...(download?[phoneDownloadItem(song)]:[]),
      ...suggestions,
      ...extra],header);
  }
  showContextMenu(anchor,[
    {label:tr(starred?'track.unfavourite':'track.favourite'),icon:starred?'ph-fill ph-heart':'ph ph-heart',active:starred,action:favourite},
    rating,
    ...queue,
    ...(download?[downloadItem(song)]:[]),
    ...suggestions,
    ...extra],header);
}

// One song kept on this computer. One that came with a list leaves with it.
function keepSong(song){
  const {rows,songs}=get(desktop.kept.state),alone=rows.some(r=>r.key==='song:'+song.id);
  return {label:tr(alone?'kept.removeSong':songs[song.id]?'kept.inList':'kept.song'),icon:'ph '+(songs[song.id]?'ph-check-circle':'ph-arrow-circle-down'),
    disabled:!alone&&!!songs[song.id],
    action:()=>(alone?desktop.kept.remove('song:'+song.id):desktop.kept.keep({kind:'song',id:song.id,title:song.title,subtitle:song.artist||'',cover:song.coverArt,songs:[song]}))
      .catch(()=>showToast(tr('kept.failedSave'),'error'))};
}

// «Descargar a la biblioteca» of a song of YouTube Music, or how its download goes. App.svelte holds the dialog.
function libraryDownload(song,track){
  if(track.source!=='youtube')return [];
  const row=downloadRow(get(serverDownloads)[track.source_id]);
  return [{label:row.state==='idle'?tr('search.download'):row.label,icon:'ph '+row.icon,micon:row.state==='idle'?'download':null,disabled:row.disabled,action:()=>askedDownload.set(song)}];
}

// «Descargar en el telefono» of the Kotlin menus, worded for the state the song is in on this phone.
const ON_PHONE={NONE:'phone.none',DOWNLOADING:'phone.downloading',DOWNLOADED:'phone.downloaded',IN_COLLECTION:'phone.inCollection',
  FAILED:'phone.failed',COLLECTION_DOWNLOADING:'phone.collectionDownloading',COLLECTION_FAILED:'phone.collectionFailed'};
// Those the menu can take off the phone. A failed one is asked for again.
const ON_ITS_OWN=new Set(['DOWNLOADING','DOWNLOADED']);
// The state comes from the native player's last report, so the menu opens at once, as in the app.
export function phoneDownloadItem(song,labels={}){
  const state=get(songDownloads)[song.id]||'NONE';
  const words={...ON_PHONE,...labels};
  return {label:tr(words[state]||words.DOWNLOADED),micon:ON_ITS_OWN.has(state)?'download_done':'download_for_offline',disabled:state.includes('COLLECTION'),
    action:async()=>{
      try{await mobile.songDownload({id:song.id,track:song,action:ON_ITS_OWN.has(state)?'remove':'save'});changed();}
      catch(e){say(e);}
    }};
}

// Kept for callers that hold a stored track reference instead of a queue song.
export const externalMenu=(anchor,track,extra=[])=>songMenu(anchor,toQueueTrack(track),{extra});

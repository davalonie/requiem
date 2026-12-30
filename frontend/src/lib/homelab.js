import { call, getSession, coverArtUrl } from './api.js';
import { timeZone } from './home.js';
import { retryStale } from './playlistEdits.js';

export const api = {
  sources: () => call('/api/sources'),
  playlists: () => call('/api/mixed-playlists'),
  playlist: id => call(`/api/mixed-playlists/${encodeURIComponent(id)}`),
  save: p => call('/api/mixed-playlists' + (p.id ? `/${p.id}` : ''), {
    method:p.id?'PUT':'POST', body:JSON.stringify({name:p.name,revision:p.revision,items:p.items})}),
  /** Reads the list, applies `edit` and saves it; again if somebody else saved it in between. */
  change: (id, edit) => retryStale(async () => {
    const now = await api.playlist(id), next = edit(now);
    return next === now ? now : api.save(next);
  }),
  people: () => call('/api/people'),
  share: (id, name) => call(`/api/mixed-playlists/${id}/members`, {method:'POST',body:JSON.stringify({name})}),
  /** A Navidrome playlist becomes a shared list. */
  shareLocal: (id, name) => call(`/api/playlists/${encodeURIComponent(id)}/share`, {method:'POST',body:JSON.stringify({name})}),
  remove: p => call(`/api/mixed-playlists/${p.id}?revision=${p.revision}`, {method:'DELETE'}),
  export: p => call(`/api/mixed-playlists/${p.id}/export-navidrome`, {method:'POST',body:JSON.stringify({revision:p.revision})}),
  capabilities: t => call(`/api/sources/${t.source}/${t.source_id}/capabilities`),
  saveSource: t => call(`/api/sources/${t.source_id}/save`,{method:"POST"}),
  recent: () => call('/api/recent-playlists'),
  homePlaylists: () => call(`/api/home/playlists?tz=${encodeURIComponent(timeZone())}`),
  homePlaylist: key => call(`/api/home/playlists/${encodeURIComponent(key)}`),
  homeArtists: () => call('/api/home/artists'),
  /** Every list, or only the one with this key. */
  refreshHome: (key='') => call(`/api/home/playlists/refresh?tz=${encodeURIComponent(timeZone())}${key?`&only=${encodeURIComponent(key)}`:''}`, {method:'POST'}),
  homeLists: () => call('/api/home/lists'),
  saveHomeLists: hidden => call('/api/home/lists', {method:'PUT',body:JSON.stringify({hidden})}),
  welcome: () => call('/api/home/welcome'),
  saveWelcome: answers => call('/api/home/welcome', {method:'PUT',body:JSON.stringify(answers)}),
  activateWeekly: () => call('/api/home/weekly', {method:'POST'}),
  /** A queue about one song ({track}) or one artist ({artist}). */
  radio: about => call('/api/home/radio', {method:'POST',body:JSON.stringify(about)}),
  blocks: () => call('/api/home/blocks'),
  /** Stops or resumes suggesting one song ({track}) or one artist ({artist}). */
  block: (what, blocked=true) => call('/api/home/blocks', {method:'PUT',body:JSON.stringify({...what,blocked})}),
  saveGenerated: key => call(`/api/home/playlists/${encodeURIComponent(key)}/save`, {method:'POST'}),
};

// The phone's bridge reads this reference into a Kotlin MusicTrack: every field it declares
// with a default must be present, never undefined (artist_mbids missing closed the app).
export function trackRef(track) {
  return {...track, album:track.album || '', duration:track.duration > 0 ? track.duration : null,
    recording_mbid:track.recording_mbid || null, isrc:track.isrc || null,
    artist_mbids:Array.isArray(track.artist_mbids) ? track.artist_mbids : []};
}

// Stable references use the existing queue/audio element, never provider URLs.
export function toQueueTrack(track, cover=null) {
  track = trackRef(track);
  return { id: track.source === 'navidrome' ? track.source_id : `${track.source}|${track.source_id}`,
    title:track.title, artist:track.artist, album:track.album, duration:track.duration,
    _musicTrack:track,
    ...(track.source === 'navidrome' ? {coverArt:track.source_id} : {_previewThumb:artUrl({...track,cover}), _previewUrl:track.source === 'youtube'
      ? `/api/preview/${encodeURIComponent(track.source_id)}` : `/api/external/${encodeURIComponent(track.source_id)}`}) };
}

// Artwork for a stored track reference: library art by id, the thumbnail saved
// with a generated item, or the public video still. Never a provider audio URL.
export function artUrl(ref, size=300) {
  if (!ref) return '';
  if (typeof ref === 'string') return ref;
  if (ref.cover) return ref.cover;
  if (ref.source === 'navidrome') return coverArtUrl(ref.source_id, size);
  if (ref.source === 'youtube') return `https://i.ytimg.com/vi/${encodeURIComponent(ref.source_id)}/mqdefault.jpg`;
  return '';
}

/** An entry of a mixed list. `_pending`: somebody else's song, still on its way to this library. */
export const entryTrack = ({track, pending}) => ({...toQueueTrack(track), ...(pending ? {_pending: true} : {})});

export function fromQueueTrack(song) {
  if (song._musicTrack) return song._musicTrack;
  const preview = song._previewUrl?.match(/^\/api\/preview\/([\w-]+)$/);
  return {source:preview?'youtube':'navidrome', source_id:preview?preview[1]:song.id,
    title:song.title || 'Unknown', artist:song.artist || 'Unknown', album:song.album || '',
    duration:song.duration > 0 ? song.duration : null,
    recording_mbid:validMbid(song.musicBrainzId)?song.musicBrainzId:null,
    artist_mbids:(song.artists||[]).map(a=>a.musicBrainzId).filter(validMbid).slice(0,20),
    isrc:(song.isrc||[]).find(value=>/^[A-Z]{2}[A-Z0-9]{3}[0-9]{7}$/.test(value))||null};
}
const validMbid=value=>typeof value==='string'&&/^[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(value);

export const accountKey = () => getSession()?.userId || null;

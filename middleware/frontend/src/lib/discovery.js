import {tr} from './i18n.js';
export function profileMessage(data) {
  if (data.state==='unavailable') return tr('discovery.unavailable');
  if (data.state==='no_similar_results') return tr('discovery.noSimilar');
  if (data.artists?.length) return tr('discovery.similar');
  return tr('discovery.none');
}
export function seedReason(seed) {
  const known=['recording_metadata','name_and_recording','conflicting_ids','multiple_artists','not_found','missing_recording_evidence','metadata_unavailable','missing_evidence'];
  return tr(known.includes(seed.reason)?`seed.${seed.reason}`:'seed.pending');
}
export function personalArtists(data) {
  // Fail closed for old/mixed snapshots, including cached responses from older servers.
  return data.version===1 ? (data.artists||[]).filter(a=>a.provenance==='similar_to_identified_seed'&&a.seeds?.length) : [];
}

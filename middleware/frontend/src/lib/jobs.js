import { writable, get } from 'svelte/store';
import { tr } from './i18n.js';
import { status as statusApi } from './api.js';

export const activeJobs = writable([]);

let pollTimer = null;

export function trackJob(jobId, artist, title) {
  activeJobs.update(jobs => [{ id: jobId, artist, title, status: 'pending', error: null }, ...jobs]);
  ensurePolling();
}

function ensurePolling() {
  if (pollTimer) return;
  pollTimer = setInterval(async () => {
    const jobs = get(activeJobs);
    let anyActive = false;
    for (const j of jobs) {
      if (j.status === 'done' || j.status === 'error' || j.status === 'cancelled') continue;
      anyActive = true;
      try {
        const s = await statusApi(j.id);
        activeJobs.update(list => list.map(x => x.id === j.id ? { ...x, status: s.status, error: s.error } : x));
      } catch (e) {
        activeJobs.update(list => list.map(x => x.id === j.id ? { ...x, error: e.message } : x));
      }
    }
    if (!anyActive) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }, 2000);
}

// The native DownloadTracker follows the server job after the user leaves the screen.
export function downloadRow(status,duplicate=false) {
  if (status==='done' || duplicate) return {state:'done',label:tr(duplicate?'download.duplicate':'download.done'),icon:'ph-check-circle',disabled:true};
  if (['error','cancelled','timeout'].includes(status)) return {state:'retry',label:tr('download.retry'),icon:'ph-arrow-clockwise',disabled:false};
  if (status) return {state:'running',label:tr('download.running'),icon:'ph-hourglass',disabled:true};
  return {state:'idle',label:tr('download.start'),icon:'ph-download-simple',disabled:false};
}

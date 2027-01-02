// The songs the server is bringing to the library, until each one ends. They are followed again when the app opens.
const ENDED = ['done', 'error', 'cancelled', 'timeout'];

/** `load` and `save` keep them; `ended({title, status, error})` is told once of each. */
export function followJobs({ask, load, save, ended, every = 2000}) {
  let jobs = {}, revision = 0, timer = null, looking = false;
  const changed = () => { revision += 1; save(Object.fromEntries(Object.entries(jobs).filter(([, job]) => !ENDED.includes(job.status)))); };
  const pending = () => Object.values(jobs).filter(job => !ENDED.includes(job.status));

  async function look() {
    if (looking) return;
    looking = true;
    for (const job of pending()) {
      let said;
      try { said = await ask(job.id); } catch { continue; } // No answer says nothing of the song.
      if (!said?.status || said.status === job.status) continue;
      job.status = said.status;
      changed();
      if (ENDED.includes(job.status)) ended({...job, error: said.error});
    }
    looking = false;
    if (!pending().length) { clearInterval(timer); timer = null; }
  }
  const go = () => { if (pending().length) timer ??= setInterval(look, every); };

  return {
    start() { jobs = {...load(), ...jobs}; revision += 1; go(); },
    follow(videoId, title, id) { jobs[videoId] = {id, title, status: 'pending'}; changed(); go(); },
    revision: () => revision,
    states: () => Object.fromEntries(Object.entries(jobs).map(([video, job]) => [video, job.status])),
    look,
  };
}

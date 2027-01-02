// The phone's own orders, through Tauri (plugins/tauri-plugin-device). The Kotlin class behind them is DevicePlugin.
import { invoke } from '@tauri-apps/api/core';

const order = name => async data => {
  try { return await invoke('plugin:device|' + name.replace(/[A-Z]/g, c => '_' + c.toLowerCase()), data); }
  catch (error) { throw new Error(error?.message ?? String(error)); }
};
const orders = names => Object.fromEntries(names.map(name => [name, order(name)]));

export const deviceLogin = orders(['defaults', 'authentik', 'setup', 'signIn', 'browserSignIn']);

export const deviceMusic = {
  ...orders(['compat', 'identity', 'request', 'logout', 'command', 'snapshot', 'deviceSettings', 'changeDeviceSetting',
    'language', 'searchHistory', 'downloads', 'offlineTracks', 'playlists', 'trackDownload', 'librarySongs', 'songDownload',
    'pin', 'unpin', 'installUpdate']),
  /** `heard(detail)` after each event the phone tells the page: `notice`, `network`, `changed` or `update`. */
  async addListener(name, heard) {
    const on = event => heard(event.detail);
    window.addEventListener('requiem-' + name, on);
    return {remove: () => window.removeEventListener('requiem-' + name, on)};
  },
};

export const deviceFiles = orders(['openBulkImport', 'pickCover', 'pickManualAudio']);

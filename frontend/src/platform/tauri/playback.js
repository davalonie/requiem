// The playback session of the installed app, through Tauri (plugins/tauri-plugin-playback, #64).
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

/** The session that is there already, with `simulated` while the platform has no engine of its own. */
export const snapshot = () => invoke('plugin:playback|snapshot');

/** A command envelope of the contract; answers with its acknowledgement. */
export const command = envelope => invoke('plugin:playback|command', {envelope});

/** `changed({revision})` after each change. Returns how to stop hearing it. */
export const onChanged = changed => listen('playback://changed', event => changed(event.payload));

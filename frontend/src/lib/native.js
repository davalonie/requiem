import { Capacitor, registerPlugin } from '@capacitor/core';
import { appLogin } from '../platform/tauri/login.js';

// Only the Android asset build can use the device bridge.
const android = import.meta.env?.MODE === 'capacitor';
// And only the installed app's build, the Tauri one.
const tauri = import.meta.env?.MODE === 'tauri';

// The sign-in page runs in its own activity, whose only plugin is the sign-in one: there is no account there yet.
export const mobileLogin = android && Capacitor.isPluginAvailable('RequiemLogin') ? registerPlugin('RequiemLogin') : tauri ? appLogin : null;

export const mobile = android && !mobileLogin ? registerPlugin('Requiem') : null;

export const mobileImport = android && !mobileLogin ? registerPlugin('RequiemImport') : null;

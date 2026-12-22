import { deviceFiles, deviceLogin, deviceMusic } from '../platform/android/device.js';
import { signedIn } from '../platform/android/page.js';
import { appLogin } from '../platform/tauri/login.js';

// Only the Android app's build can use the phone's orders (#67).
const android = import.meta.env?.MODE === 'android';
// And only the build for the other systems, the base of the installed app (#64).
const tauri = import.meta.env?.MODE === 'tauri';

// Without an account the page is the sign-in one, and it loads again when there is one.
export const mobileLogin = android && !signedIn ? deviceLogin : tauri ? appLogin : null;

export const mobile = android && signedIn ? deviceMusic : null;

export const mobileImport = android && signedIn ? deviceFiles : null;

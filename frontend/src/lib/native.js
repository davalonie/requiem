import { deviceFiles, deviceLogin, deviceMusic } from '../platform/android/device.js';
import { signedIn } from '../platform/android/page.js';
import { appLogin } from '../platform/tauri/login.js';
import { createDesktop, desktopLogin } from '../platform/desktop/app.js';

// Only the Android app's build can use the phone's orders (#67).
const android = import.meta.env?.MODE === 'android';
// And only the build for the other systems, the base of the installed app (#64).
const tauri = import.meta.env?.MODE === 'tauri';

/** The computer app (#66): the browser's interface and player, with its own sound and its own way to the server. */
export const desktop = import.meta.env?.MODE === 'desktop' ? createDesktop() : null;

// Without an account the page is the sign-in one, and it loads again when there is one.
export const mobileLogin = android && !signedIn ? deviceLogin : tauri ? appLogin : desktop ? desktopLogin : null;

export const mobile = android && signedIn ? deviceMusic : null;

export const mobileImport = android && signedIn ? deviceFiles : null;

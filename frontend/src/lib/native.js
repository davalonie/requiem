import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { deviceFiles, deviceLogin, deviceMusic } from '../platform/android/device.js';
import { signedIn } from '../platform/phone.js';
import { createDesktop, desktopLogin } from '../platform/desktop/app.js';
import { createKept } from '../platform/desktop/kept.js';
import { createIphone } from '../platform/ios/device.js';

// Each installed app is a build of its own: only Android's can use the phone's orders (#67), and so on.
const mode = import.meta.env?.MODE;
const android = mode === 'android', ios = mode === 'ios';

/** The computer app (#66): the browser's interface and player, with its own sound and its own way to the server. */
export const desktop = mode === 'desktop' ? createDesktop() : null;

// Without an account the page is the sign-in one, and it loads again when there is one.
const iphoneLogin = {...desktopLogin, signIn: async who => { await desktopLogin.signIn(who); location.reload(); }};
export const mobileLogin = android && !signedIn ? deviceLogin : ios && !signedIn ? iphoneLogin : desktop ? desktopLogin : null;

// The phone apps: the same interface over the phone's own player.
const iphone = ios && signedIn ? createIphone({ask: invoke, listen, kept: createKept(invoke, listen), fetch: globalThis.fetch.bind(globalThis),
  storage: localStorage, reload: () => location.reload()}) : null;
export const mobile = android && signedIn ? deviceMusic : iphone?.music ?? null;

export const mobileImport = android && signedIn ? deviceFiles : iphone?.files ?? null;

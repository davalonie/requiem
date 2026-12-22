// What the sign-in page asks the device, with the names of Android's sign-in plugin. The base of the app (#64)
// has no account yet: each platform keeps the session its own way (#66, #67, #55).
import { tr } from '../../lib/i18n.js';
import { snapshot } from './playback.js';

export const appLogin = {
  defaults: async () => ({server: '', username: ''}),
  authentik: async () => ({enabled: false}),
  setup: async () => ({needsAdmin: false}),
  signIn: async () => { throw new Error(tr('login.notYet')); },
  browserSignIn: async () => { throw new Error(tr('login.notYet')); },
  /** The playback session, which is there before anybody signs in. */
  player: snapshot,
};

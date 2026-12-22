// What the «Cuentas» panel says about an account (#21): what is ready and what is still pending.
import {tr} from './i18n.js';

export function accountStatus(a) {
  // The server retries the private library assignment using the saved Navidrome identity.
  return a.library_id
    ? {text: tr('accounts.libraryReady'), ready: true, retry: false}
    : {text: tr('accounts.retryLibrary'), ready: false, retry: true};
}

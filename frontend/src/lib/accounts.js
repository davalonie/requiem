// What the «Cuentas» panel says about an account (#21): what is ready and what is still pending.
import {tr} from './i18n.js';

export function accountStatus(a) {
  // 1.0 retries the private library assignment using the saved Navidrome identity.
  if (!('aurral' in a)) return a.library_id
    ? {text: tr('accounts.libraryReady'), ready: true, retry: false}
    : {text: tr('accounts.retryLibrary'), ready: false, retry: true};
  if (!a.library_id) return {text: tr('accounts.libraryPending'), ready: false, retry: false};
  if (a.aurral === 'pending') return {text: tr('accounts.recommendationsPending'), ready: false, retry: true};
  if (a.aurral === 'off') return {text: tr('accounts.recommendationsOff'), ready: true, retry: false};
  return {text: tr('accounts.ready'), ready: true, retry: false};
}

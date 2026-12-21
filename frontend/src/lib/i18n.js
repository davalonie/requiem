// Interface language (#17): Spanish and English. The first use follows the browser or the phone; Ajustes can pick
// one and go back to «Usar el idioma del sistema». Song, artist and playlist names are data and never translated.
import {derived, get, writable} from 'svelte/store';
import messages from './i18n/messages.js';

export const LANGUAGES = ['es', 'en'];
const KEY = 'requiem.language';
const storage = () => globalThis.localStorage;

export function systemLanguage(list = globalThis.navigator?.languages || [globalThis.navigator?.language]) {
  for (const tag of list || []) {
    const base = String(tag || '').toLowerCase().split('-')[0];
    if (LANGUAGES.includes(base)) return base;
  }
  return 'es';
}

const saved = storage()?.getItem(KEY);
export const choice = writable(LANGUAGES.includes(saved) ? saved : 'system');
// On the phone the WebView keeps the language it started with; the app passes the phone's own when it changes.
const phoneLanguages = writable(null);
export const useSystemLanguages = list => phoneLanguages.set(list);
export const language = derived([choice, phoneLanguages], ([c, phone]) => c === 'system' ? systemLanguage(phone ?? undefined) : c);

const plurals = {};
function format(lang, value) {
  return typeof value === 'number' ? new Intl.NumberFormat(lang).format(value) : value;
}

/** The text of `key` in `lang`; `{name}` takes vars.name, and an entry with one/other picks by vars.count. */
export function translate(lang, key, vars = {}) {
  const entry = messages[key];
  if (!entry) return key;
  let text = entry[LANGUAGES.indexOf(lang)] ?? entry[0];
  if (typeof text === 'object') {
    plurals[lang] ??= new Intl.PluralRules(lang);
    text = text[plurals[lang].select(Number(vars.count) || 0)] ?? text.other;
  }
  return text.replace(/\{(\w+)\}/g, (match, name) => name in vars ? format(lang, vars[name]) : match);
}

export const t = derived(language, lang => (key, vars) => translate(lang, key, vars));
/** For plain modules: the text in the language chosen right now. */
export const tr = (key, vars) => translate(get(language), key, vars);
export const locale = () => get(language) === 'en' ? 'en-GB' : 'es-ES';

/** On the phone Android keeps the choice: the page takes it, and the phone's language, without asking back. */
export function adopt({choice: value, system} = {}) {
  if (system) phoneLanguages.set([system]);
  if (value) { const next = LANGUAGES.includes(value) ? value : 'system'; choice.set(next); if (next === 'system') storage()?.removeItem(KEY); else storage()?.setItem(KEY, next); }
}

export function choose(value) {
  const next = LANGUAGES.includes(value) ? value : 'system';
  choice.set(next);
  if (next === 'system') storage()?.removeItem(KEY); else storage()?.setItem(KEY, next);
}

if (globalThis.document) language.subscribe(lang => { document.documentElement.lang = lang; });

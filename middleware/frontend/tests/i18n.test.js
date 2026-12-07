import test from 'node:test';
import assert from 'node:assert/strict';
import {readdirSync, readFileSync, statSync} from 'node:fs';
import {join, relative} from 'node:path';
import messages, {areas} from '../src/lib/i18n/messages.js';
import {get} from 'svelte/store';
import {adopt, choice, choose, language, systemLanguage, translate, useSystemLanguages} from '../src/lib/i18n.js';

const SRC = new URL('../src/', import.meta.url).pathname;
const files = dir => readdirSync(dir).flatMap(name => {
  const path = join(dir, name);
  return statSync(path).isDirectory() ? files(path) : /\.(js|svelte)$/.test(name) ? [path] : [];
});
const placeholders = text => [...String(text).matchAll(/\{(\w+)\}/g)].map(m => m[1]).sort();
const forms = value => typeof value === 'object' ? Object.values(value) : [value];

test('every text has Spanish and English, with the same placeholders and plural shape', () => {
  for (const [key, entry] of Object.entries(messages)) {
    assert.equal(entry.length, 2, key);
    const [es, en] = entry;
    assert.equal(typeof es, typeof en, `${key}: plural in one language only`);
    if (typeof es === 'object') {
      assert.deepEqual(Object.keys(es).sort(), ['one', 'other'], key);
      assert.deepEqual(Object.keys(en).sort(), ['one', 'other'], key);
    }
    for (const text of [...forms(es), ...forms(en)]) assert.ok(String(text).trim(), `${key}: empty text`);
    const wanted = placeholders(forms(es).join(' '));
    assert.deepEqual([...new Set(placeholders(forms(en).join(' ')))], [...new Set(wanted)], `${key}: placeholders differ`);
  }
});

test('no key is defined in two areas', () => {
  const seen = new Map();
  for (const [area, entries] of Object.entries(areas)) {
    for (const key of Object.keys(entries)) {
      assert.ok(!seen.has(key), `${key} is in ${seen.get(key)} and ${area}`);
      seen.set(key, area);
    }
  }
});

test('the first language is the browser or phone one, Spanish when it is neither', () => {
  assert.equal(systemLanguage(['en-US', 'es-ES']), 'en');
  assert.equal(systemLanguage(['fr-FR', 'es-MX']), 'es');
  assert.equal(systemLanguage(['de-DE']), 'es');
  assert.equal(systemLanguage([]), 'es');
  assert.equal(systemLanguage(['EN']), 'en');
});

test('on the phone «system» follows the language the app reports, not the one the WebView started with', () => {
  choose('system');
  assert.equal(get(language), 'es');
  useSystemLanguages(['en-GB']);
  assert.equal(get(language), 'en');
  choose('es');
  assert.equal(get(language), 'es');
  choose('system');
  useSystemLanguages(null);
});

test('on the phone the page takes the language Android keeps, also when it was changed in Android', () => {
  choose('es');
  adopt({choice: 'system', system: 'en-US'});
  assert.equal(get(choice), 'system');
  assert.equal(get(language), 'en');
  adopt({choice: 'es', system: 'en-US'});
  assert.equal(get(language), 'es');
  choose('system');
  useSystemLanguages(null);
});

test('a text takes its values and picks the plural form', () => {
  assert.equal(translate('es', 'common.songs', {count: 1}), '1 canción');
  assert.equal(translate('en', 'common.songs', {count: 3}), '3 songs');
  assert.equal(translate('en', 'home.open', {name: 'Bruma'}), 'Open Bruma');
  assert.equal(translate('en', 'no.such.key'), 'no.such.key');
});

// Comments are left out: they are for developers. Server protocol strings and the language's own name stay.
const ALLOWED = [/^lib\/importReviewMessages\.js:/, /^lib\/textSearch\.js:/, /^lib\/fastScroll\.js:.*'Ñ'/, /'Español'/];
function code(path) {
  let css = false;
  return readFileSync(path, 'utf8').split('\n').map((line, i) => {
    if (line.includes('<style')) css = true;
    if (line.includes('</style')) { css = false; return [i + 1, '']; }
    const text = css ? '' : line.replace(/<!--.*?-->|\/\*.*?\*\/|(^|\s)\/\/\s.*$/g, '').trim();
    return [i + 1, /^(\/\/|\/?\*|<!--)/.test(text) ? '' : text];
  });
}

test('the interface has no Spanish text outside lib/i18n', () => {
  const found = [];
  for (const path of files(SRC)) {
    const name = relative(SRC, path);
    if (name.startsWith('lib/i18n')) continue;
    for (const [n, text] of code(path)) {
      const where = `${name}:${n}: ${text}`;
      if (/[áéíóúñ¿¡]/i.test(text) && !ALLOWED.some(rule => rule.test(where))) found.push(where);
    }
  }
  assert.deepEqual(found, []);
});

test('every key the interface asks for exists', () => {
  const missing = [];
  for (const path of files(SRC)) {
    for (const [, text] of code(path)) {
      for (const m of text.matchAll(/\b(?:\$t|tr)\(\s*'([\w.]+)'/g)) if (!(m[1] in messages)) missing.push(`${relative(SRC, path)}: ${m[1]}`);
    }
  }
  assert.deepEqual(missing, []);
});

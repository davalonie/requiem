import test from 'node:test';
import assert from 'node:assert/strict';
import {findUpdate, notNow, releasePage} from '../src/lib/updates.js';

const box = () => { const kept = {}; return {getItem: k => kept[k] ?? null, setItem: (k, v) => { kept[k] = v; }}; };
const app = (version, problem) => async () => ({version, problem});
const says = (body, asked = []) => async path => { asked.push(path); if (body instanceof Error) throw body; return body; };

test('the app says its version and hears of the server\'s', async () => {
  const asked = [], storage = box();
  const ask = says({version: '1.0.0', app: '1.0.0'}, asked);
  const notice = await findUpdate({app: app('1.0.0-rc.5'), ask, storage});
  assert.deepEqual(notice, {kind: 'app', version: '1.0.0', own: '1.0.0-rc.5'});
  assert.deepEqual(asked, ['/api/updates?app=1.0.0-rc.5']);
  notNow(notice, storage);
  assert.equal(await findUpdate({app: app('1.0.0-rc.5'), ask, storage}), null);
  assert.equal((await findUpdate({app: app('1.0.0-rc.5'), ask: says({version: '1.0.1', app: '1.0.1'}), storage})).version, '1.0.1');
});

test('a newer release is for after the app, and is put off apart', async () => {
  const storage = box(), server = {allowed: true, on: true, latest: '1.1.0'};
  const both = says({version: '1.0.1', app: '1.0.1', server});
  const first = await findUpdate({app: app('1.0.0'), ask: both, storage});
  assert.equal(first.kind, 'app');
  notNow(first, storage);
  assert.equal(await findUpdate({app: app('1.0.0'), ask: both, storage}), null);
  const inBrowser = {ask: says({version: '1.0.1', app: null, server}), storage};
  const second = await findUpdate(inBrowser);
  assert.deepEqual(second, {kind: 'server', version: '1.1.0', own: '1.0.1'});
  notNow(second, storage);
  assert.equal(await findUpdate(inBrowser), null);
});

test('when they do not understand each other it is said, also by an older server and after «Ahora no»', async () => {
  const storage = box(), problem = {message: 'Actualiza', update: 'app'};
  notNow({kind: 'app', version: '2.0.0'}, storage);
  const known = await findUpdate({app: app('1.0.0', problem), ask: says({version: '2.0.0', app: '2.0.0'}), storage});
  assert.deepEqual(known, {kind: 'problem', message: 'Actualiza', update: 'app', version: '2.0.0'});
  const old = await findUpdate({app: app('1.0.0', problem), ask: says(new Error('404')), storage});
  assert.deepEqual(old, {kind: 'problem', message: 'Actualiza', update: 'app', version: null});
});

test('an older server, no connection and a broken storage say nothing', async () => {
  const broken = {getItem() { throw new Error('full'); }, setItem() { throw new Error('full'); }};
  assert.equal(await findUpdate({ask: says(new Error('404')), storage: box()}), null);
  assert.equal(await findUpdate({app: async () => { throw new Error('gone'); }, ask: says({version: '1.0.0', app: null}), storage: broken}), null);
  notNow({kind: 'app', version: '1'}, broken);
});

test('the page of a version is always of the project', () => {
  assert.equal(releasePage('1.0.0-rc.5'), 'https://github.com/davalonie/requiem/releases/tag/v1.0.0-rc.5');
  assert.ok(releasePage('../../x').startsWith('https://github.com/davalonie/requiem/releases/tag/v..%2F'));
});

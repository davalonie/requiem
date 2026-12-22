import test from 'node:test';
import assert from 'node:assert/strict';
import {changes, listText, timeZone} from '../src/lib/home.js';
import {choose} from '../src/lib/i18n.js';
import messages from '../src/lib/i18n/messages.js';

const list = (key, name = 'x', description = '') => ({key, name, description});

test('a generated list is named in the chosen language and artists keep their names', () => {
  const mix = list('similar:1', 'Mix Faro Sur', 'Artistas similares a Faro Sur: Ola Lenta, Mar y Costa.');
  const many = list('genre:rnb-soul', 'Mix R&B y soul', 'Canciones de Ana y Bea, Mar, Sol y mas.');
  choose('es');
  assert.deepEqual(listText(mix), {name: 'Mix Faro Sur', label: 'Faro Sur',
    description: 'Artistas similares a Faro Sur: Ola Lenta, Mar y Costa.'});
  assert.equal(listText(many).name, 'Mix R&B y soul');
  assert.equal(listText(many).description, 'Canciones de Ana y Bea, Mar, Sol y más.');
  choose('en');
  assert.equal(listText(mix).description, 'Artists similar to Faro Sur: Ola Lenta, Mar and Costa.');
  assert.deepEqual(listText(many), {name: 'R&B and soul mix', label: 'R&B and soul',
    description: 'Songs by Ana y Bea, Mar, Sol and more.'});
  assert.equal(listText(list('genre:jazz', 'Mix Jazz', 'Canciones conocidas de este género.')).description, 'Well-known songs of this genre.');
  assert.deepEqual([listText(list('daily')).name, listText(list('daily')).label], ['Daily mix', 'Daily']);
  choose('system');
});

test('every list and genre the server offers has a name', () => {
  for (const key of ['daily', 'weekly', 'radar', 'similar', 'genre', 'repeat', 'rediscover']) {
    assert.ok(messages[`choices.list.${key}`] && messages[`choices.listText.${key}`], key);
  }
  for (const slug of ['pop', 'hip-hop', 'trap', 'reggaeton', 'latin', 'flamenco', 'rock', 'indie', 'electronic', 'rnb-soul',
    'metal', 'punk', 'folk', 'jazz', 'blues', 'reggae', 'country', 'classical']) assert.ok(messages[`genre.${slug}`], slug);
});

test('only what the person changed is sent', () => {
  const before = {artists: [{name: 'Faro Sur', channelId: 'UC1'}], genres: ['pop', 'rock'], profile: 'balanced', external: true};
  assert.equal(changes(before, {...before, artists: [...before.artists], genres: ['rock', 'pop']}), null);
  assert.deepEqual(changes(before, {...before, external: false}), {external: false});
  assert.deepEqual(changes(before, {artists: [{name: 'Mar', channelId: 'UC2', thumbnail: 'x'}], genres: [], profile: 'discovery', external: true}),
    {artists: [{name: 'Mar', channelId: 'UC2'}], genres: [], profile: 'discovery'});
});

test('the zone is the browser\'s', () => assert.match(timeZone(), /^[A-Za-z_]+(\/[A-Za-z_+\-0-9/]+)?$/));

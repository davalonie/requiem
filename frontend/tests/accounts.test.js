import test from 'node:test';
import assert from 'node:assert/strict';
import {accountStatus} from '../src/lib/accounts.js';

test('the panel says what an account still lacks and offers a retry only for recommendations', () => {
  assert.deepEqual(accountStatus({library_id: null, aurral: 'pending'}),
    {text: 'Biblioteca pendiente: repite el alta con el mismo usuario y contraseña', ready: false, retry: false});
  assert.deepEqual(accountStatus({library_id: 2, aurral: 'pending'}), {text: 'Biblioteca lista · Recomendaciones pendientes', ready: false, retry: true});
  assert.equal(accountStatus({library_id: 2, aurral: 'ready'}).text, 'Biblioteca y recomendaciones listas');
  assert.equal(accountStatus({library_id: 2, aurral: 'off'}).ready, true);
});

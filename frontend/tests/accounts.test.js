import test from 'node:test';
import assert from 'node:assert/strict';
import {accountStatus} from '../src/lib/accounts.js';

test('the panel offers a retry only for a missing library', () => {
  assert.deepEqual(accountStatus({user_id: 'a', library_id: null}),
    {text: 'Falta asignar la biblioteca privada', ready: false, retry: true});
  assert.deepEqual(accountStatus({user_id: 'b', library_id: 3}),
    {text: 'Biblioteca lista', ready: true, retry: false});
});

import test from 'node:test';
import assert from 'node:assert/strict';
import {rescanResult, rescanFailure, downloadsError} from '../src/lib/libraryStatus.js';

test('«Biblioteca escaneada» only when the scan is confirmed finished', () => {
  assert.deepEqual(rescanResult({status: 'done'}), {text: 'Biblioteca escaneada.', ok: true});
  assert.match(rescanResult({status: 'requested'}).text, /^Escaneo solicitado\./);
  assert.match(rescanResult({ok: true}).text, /^Escaneo solicitado\./);
});

test('a failed scan says why, from the server detail when there is one', () => {
  const refused = Object.assign(new Error('El servicio no esta disponible.'), {status: 502, detail: 'No se pudo conectar con Navidrome.'});
  assert.equal(rescanFailure(refused), 'No se pudo escanear la biblioteca. No se pudo conectar con Navidrome.');
  assert.equal(rescanFailure(new Error('No se pudo conectar.')), 'No se pudo escanear la biblioteca. No se pudo conectar.');
  assert.equal(rescanFailure(null), 'No se pudo escanear la biblioteca.');
});

test('downloads: a first load that fails is not an empty history', () => {
  assert.equal(downloadsError('Sin red.', false), 'No se pudieron cargar las descargas. Sin red.');
  assert.equal(downloadsError('Sin red.', true), 'No se pudo actualizar la lista de descargas. Sin red.');
});

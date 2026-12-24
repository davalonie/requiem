import test from 'node:test';
import assert from 'node:assert/strict';
import {deleteConfirm, deleteEach, deleteSummary, pendingPositions} from '../src/lib/bulkDelete.js';

const a = {id: 'a', title: 'Vigo'}, b = {id: 'b', title: 'Oporto'};
const server = answers => async id => { if (answers[id] !== 200) throw new Error(answers[id]); };
const busy = 'El servicio no esta disponible.';

test('every result is kept apart: all deleted, some deleted, none deleted', async () => {
  let r = await deleteEach([a, b], server({a: 200, b: 200}));
  assert.deepEqual(r.deleted.map(s => s.id), ['a', 'b']); assert.equal(r.failed.length, 0);
  assert.equal(deleteSummary(r), 'Se quitaron 2 canciones de tu biblioteca.');

  r = await deleteEach([a, b], server({a: 200, b: busy}));
  assert.deepEqual(r.deleted.map(s => s.id), ['a']); assert.deepEqual(r.failed.map(f => f.song.id), ['b']);
  assert.equal(deleteSummary(r), `Se quitó 1 de 2 canciones. No se pudo quitar «Oporto». ${busy} Sigue seleccionada para reintentarlo.`);

  r = await deleteEach([a, b], server({a: busy, b: busy}));
  assert.equal(r.deleted.length, 0);
  assert.equal(deleteSummary(r), `No se pudo quitar ninguna de las 2 canciones: «Vigo», «Oporto». ${busy} Siguen seleccionadas para reintentarlo.`);
});

test('different reasons are not mixed into one, and long lists are shortened', async () => {
  const many = ['1', '2', '3', '4', '5'].map(id => ({id, title: `T${id}`}));
  const r = await deleteEach(many, async id => { throw new Error(id === '1' ? 'uno' : 'otro'); });
  assert.equal(deleteSummary(r), 'No se pudo quitar ninguna de las 5 canciones: «T1», «T2», «T3» y 2 más. Siguen seleccionadas para reintentarlo.');
  assert.equal(deleteSummary(await deleteEach([a], server({a: busy}))), `No se pudo quitar «Vigo». ${busy} Sigue seleccionada para reintentarlo.`);
  assert.equal(deleteSummary(await deleteEach([a], server({a: 200}))), 'Se quitó 1 canción de tu biblioteca.');
});

test('a song selected twice is deleted once', async () => {
  const calls = [];
  await deleteEach([a, b, a], async id => { calls.push(id); });
  assert.deepEqual(calls, ['a', 'b']);
});

test('pending songs are found again by id after the list reloads in another order', () => {
  const reloaded = [{id: 'c'}, {id: 'b'}, {id: 'd'}, {id: 'b'}];
  assert.deepEqual([...pendingPositions(reloaded, new Set(['b']))], [1, 3]);
  assert.equal(pendingPositions(reloaded, new Set(['x'])).size, 0);
});

test('the confirmation says the songs leave your library and your playlists', () => {
  assert.match(deleteConfirm(2), /^¿Quitar 2 canciones de tu biblioteca\? También salen de tus playlists\./);
  assert.match(deleteConfirm(1), /^¿Quitar 1 canción de tu biblioteca\? También sale de tus playlists\.$/);
});

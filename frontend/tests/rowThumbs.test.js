import test from 'node:test';
import assert from 'node:assert/strict';
globalThis.localStorage ??= {getItem:()=>null,setItem(){},removeItem(){},key:()=>null,length:0};
const {rowThumbs} = await import('../src/lib/lists.js');

test('albums and releases show their cover once: rows without thumbnails', () => {
  assert.equal(rowThumbs('album'), false);
  assert.equal(rowThumbs('release'), false);
});

test('lists that mix records keep a thumbnail per song', () => {
  for (const type of ['local', 'mixed', 'generated', 'liked']) assert.equal(rowThumbs(type), true);
});

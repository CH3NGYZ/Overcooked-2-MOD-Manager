import assert from 'node:assert/strict'
import test from 'node:test'
import { useOnlineSortMode } from '../src/composables/useOnlineSortMode.ts'

test('online install pages start with their new defaults and remember subsequent choices', t => {
  const saved = new Map([['oc2-online-sort-maps-v1', 'name'], ['oc2-online-sort-mods-v1', 'time']])
  const previousStorage = Object.getOwnPropertyDescriptor(globalThis, 'localStorage')
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: key => saved.get(key) ?? null,
    setItem: (key, value) => saved.set(key, value),
  } })
  t.after(() => {
    if (previousStorage) Object.defineProperty(globalThis, 'localStorage', previousStorage)
    else delete globalThis.localStorage
  })

  const mods = useOnlineSortMode('mods')
  const maps = useOnlineSortMode('maps')
  assert.equal(mods.value, 'name')
  assert.equal(maps.value, 'time')
  mods.value = 'time'
  maps.value = 'name'
  assert.equal(saved.get('oc2-online-sort-mods-v2'), 'time')
  assert.equal(saved.get('oc2-online-sort-maps-v2'), 'name')
  assert.equal(useOnlineSortMode('mods').value, 'time')
  assert.equal(useOnlineSortMode('maps').value, 'name')
})

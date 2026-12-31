import assert from 'node:assert/strict'
import test from 'node:test'
import { readFile } from 'node:fs/promises'
import { setup, snapshot, tick } from './fixtures/diychef-editor.mjs'

test('version-blocked stops the file subscription and a later compatible open restores it', async t => {
  let opens = 0
  let subscriptions = 0
  let stops = 0
  let validates = 0
  let saves = 0
  const { editor } = await setup(t, {
    filesSubscribe: async () => {
      subscriptions += 1
      return () => { stops += 1 }
    },
    api: {
      diyChefOpen: async () => {
        opens += 1
        return opens === 1
          ? { status: 'version_blocked', candidates: [] }
          : { status: 'ready', candidates: [], snapshot: snapshot() }
      },
      diyChefValidate: async () => { validates += 1; return { diagnostics: [], changes: [], save_blocking: false } },
      diyChefSave: async () => { saves += 1; return snapshot() },
    },
  })

  await editor.open()
  assert.equal(editor.opened.value.status, 'version_blocked')
  assert.equal(editor.snapshot.value, null)
  assert.equal(subscriptions, 1)
  assert.equal(stops, 1)
  globalThis.__chefFilesEvent({ target_id: 'target', generation: 7, resources_changed: true })
  await tick()
  assert.equal(editor.pendingFiles.value, null)
  assert.equal(await editor.save(), true)
  assert.equal(validates, 0)
  assert.equal(saves, 0)

  await editor.open()
  assert.equal(editor.opened.value.status, 'ready')
  assert.ok(editor.snapshot.value)
  assert.equal(subscriptions, 2)
  assert.equal(stops, 1)
})

test('blocked view has no header actions or editor body, and preserves the exact Chinese prompt', async () => {
  const source = await readFile(new URL('../src/views/DiyChefView.vue', import.meta.url), 'utf8')
  const locale = await readFile(new URL('../src/locale/diychef/errors.ts', import.meta.url), 'utf8')
  assert.match(source, /Teleport v-if="opened\?\.status !== 'version_blocked'"/)
  assert.match(source, /<template v-if="opened\?\.status !== 'version_blocked'">/)
  assert.match(locale, /由于 3\.0\.0 已在游戏内提供便捷的 MOD 管理入口，请前往游戏内进行管理。/)
})

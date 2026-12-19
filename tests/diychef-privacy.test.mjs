import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'
import { setup, snapshot, tick, valid } from './fixtures/diychef-editor.mjs'
import { changeChefHat, changeResourcePrivacy, copyEditState, createChefDraft, disableAllChefs, disableChefs, draftSignature, removeProblemRow, resetChefDraft, toggleChef } from '../src/diychef/draft.ts'
import { projectChefs } from '../src/diychef/projection.ts'

const wizard = { kind: 'known', hat_id: 'hat:Wizardhat' }
const setting = (id, value = true) => new Map([[id, value]])
const tiles = (data, state) => {
  const { enabled, disabled } = projectChefs(data, state, { query: '', sources: [], statuses: [] })
  return Object.fromEntries([...enabled, ...disabled].map(item => [item.chef.id, item]))
}

test('old snapshots use empty privacy arrays and do not support privacy edits', () => {
  const data = snapshot()
  const state = { draft: createChefDraft(data) }
  assert.deepEqual(state.draft.private_chef_ids, [])
  assert.deepEqual(state.draft.private_hat_ids, [])
  assert.equal(tiles(data, state).fox.privacy, null)
  assert.equal(changeResourcePrivacy(state, data, 'chef', setting('fox')), state)
})

test('privacy keys are global and separate from hat bindings and chef enablement', () => {
  const data = snapshot()
  data.target.supports_privacy = true
  let state = changeChefHat({ draft: createChefDraft(data) }, ['cat', 'fox'], wizard)
  assert.equal(changeResourcePrivacy(state, data, 'chef', setting('fox')), state)
  state = changeResourcePrivacy(state, data, 'hat', setting(wizard.hat_id))
  const cards = tiles(data, state)
  assert.equal(cards.cat.privacy.chef, null)
  assert.equal(cards.cat.privacy.hat.private, true)
  assert.equal(cards.fox.privacy.chef, null)
  assert.equal(cards.fox.privacy.hat.private, true)
  assert.equal(cards.fox.enabled, false)
  const active = changeResourcePrivacy(toggleChef(state, data, 'fox').state, data, 'chef', setting('fox'))
  assert.equal(tiles(data, active).fox.privacy.chef, true)
  assert.equal(cards.owl.privacy.hat, null)
  for (const id of ['hat:', 'hat:None', 'hat:Fancy', 'hat:Broken', 'hat:Unknown']) {
    assert.equal(changeResourcePrivacy(state, data, 'hat', setting(id)), state)
  }
  assert.equal(changeResourcePrivacy(state, data, 'chef', setting('cat')), state)
  assert.equal(changeResourcePrivacy(state, data, 'hat', setting(wizard.hat_id)), state)
  const reassign = changeChefHat(state, 'fox', { kind: 'known', hat_id: 'hat:None' })
  assert.equal(tiles(data, reassign).fox.privacy.hat, null)
  assert.equal(tiles(data, reassign).cat.privacy.hat.private, true)
  const unlocked = changeResourcePrivacy(state, data, 'hat', setting(wizard.hat_id, false))
  assert.deepEqual(unlocked.draft.hat_bindings, state.draft.hat_bindings)
  assert.equal(tiles(data, unlocked).cat.privacy.hat.private, false)
  assert.equal(tiles(data, unlocked).fox.privacy.hat.private, false)
})

test('case-insensitive PRIVATE_HAT keys exclude reserved names and ambiguous catalog IDs', () => {
  const data = snapshot()
  data.target.supports_privacy = true
  const original = data.hats.find(hat => hat.id === wizard.hat_id)
  const reserved = ['None', 'Fancy', 'Santa', 'Festive', 'Baseballcap', 'Baseball', '@default']
  const blocked = ['hAt_wIZARDHAT', 'WIZARDHAT', 'HaT_', ...reserved.flatMap(name => [name.toUpperCase(), `hAt_${name.toUpperCase()}`])]
  const eligible = 'HaT_MiXeD'
  for (const name of [...blocked, eligible]) data.hats.push({ ...original, config_value: name, id: `hat:${name}` })
  data.hats.push({ ...original, config_value: 'mixed', id: 'hat:mixed', resource_state: 'invalid' })
  const state = changeChefHat({ draft: createChefDraft(data) }, 'cat', wizard)
  for (const id of [wizard.hat_id, ...blocked.map(name => `hat:${name}`)]) {
    assert.equal(changeResourcePrivacy(state, data, 'hat', setting(id)), state, id)
  }
  assert.equal(tiles(data, state).cat.privacy.hat, null)
  const eligibleId = `hat:${eligible}`
  const assigned = changeChefHat(state, 'cat', { kind: 'known', hat_id: eligibleId })
  const locked = changeResourcePrivacy(assigned, data, 'hat', setting(eligibleId))
  assert.deepEqual(locked.draft.private_hat_ids, [eligibleId], 'the normalized key never replaces the IPC catalog ID')
  assert.equal(tiles(data, locked).cat.privacy.hat.private, true)
})

test('all paths that remove an enabled row also remove its chef privacy flag, but keep global hat privacy', () => {
  const data = snapshot()
  data.target.supports_privacy = true
  const enabled = toggleChef({ draft: createChefDraft(data) }, data, 'fox').state
  enabled.draft.entries[1].row_id = 'fox-row'
  const privateChef = changeResourcePrivacy(enabled, data, 'chef', setting('fox'))
  const state = changeResourcePrivacy(privateChef, data, 'hat', setting(wizard.hat_id))
  for (const next of [toggleChef(state, data, 'fox').state, disableChefs(state, data, ['fox']).state, disableAllChefs(state, data).state,
    removeProblemRow(state, data, 'fox-row').state, resetChefDraft(state, data, 'restore_default')]) {
    assert.deepEqual(next.draft.private_chef_ids, [])
    assert.deepEqual(next.draft.private_hat_ids, [wizard.hat_id])
    assert.deepEqual(next.draft.entries.map(entry => entry.chef_ref.chef_id), ['cat'])
  }
})

test('draft signatures compare privacy by membership and copies detach the arrays', () => {
  const data = snapshot()
  data.selection.private_chef_ids = ['owl', 'fox']
  data.selection.private_hat_ids = [wizard.hat_id]
  const state = { draft: createChefDraft(data) }
  const copy = copyEditState(state)
  copy.draft.private_chef_ids.reverse()
  assert.equal(draftSignature(copy.draft), draftSignature(state.draft))
  copy.draft.private_hat_ids.pop()
  assert.notEqual(draftSignature(copy.draft), draftSignature(state.draft))
  assert.deepEqual(state.draft.private_chef_ids, ['owl', 'fox'])
  assert.notEqual(state.draft.private_chef_ids, data.selection.private_chef_ids)
  assert.deepEqual(state.draft.private_hat_ids, [wizard.hat_id])
})

test('the editor undoes, saves and reloads privacy-only or combined assignments without enabling chefs', async t => {
  let validated
  const { editor, initial } = await setup(t, { target: { supports_privacy: true }, api: {
    diyChefValidate: async (_session, draft) => { validated = structuredClone(draft); return valid() },
  } })
  await editor.open()
  editor.changeHat(['fox', 'owl'], null, setting(wizard.hat_id))
  assert.equal(editor.dirty.value, true)
  assert.deepEqual(editor.state.value.draft.hat_bindings, { cat: initial.selection.entries[0].hat_ref })
  editor.undo()
  assert.equal(editor.dirty.value, false)
  editor.togglePrivacy('chef', 'fox', true)
  assert.equal(editor.dirty.value, false, 'disabling does not make chef privacy writable')
  editor.toggle('fox')
  editor.togglePrivacy('chef', 'fox', true)
  editor.changeHat('owl', wizard, setting(wizard.hat_id))
  assert.equal(await editor.save(), true)
  assert.equal(editor.dirty.value, false)
  assert.deepEqual(validated.private_chef_ids, ['fox'])
  assert.deepEqual(validated.private_hat_ids, [wizard.hat_id])
  assert.deepEqual(validated.entries.map(entry => entry.chef_ref.chef_id), ['cat', 'fox'])
  assert.deepEqual(validated.hat_bindings.owl, wizard)
  assert.deepEqual(validated.hat_bindings.cat, initial.selection.entries[0].hat_ref)
  editor.changeHat(['cat', 'fox', 'owl'], wizard, setting(wizard.hat_id, false))
  assert.equal(editor.dirty.value, true)
  assert.deepEqual(editor.state.value.draft.private_hat_ids, [])
  assert.deepEqual(editor.state.value.draft.entries.map(entry => entry.chef_ref.chef_id), ['cat', 'fox'])
  await editor.open()
  assert.deepEqual(editor.state.value.draft.private_hat_ids, [wizard.hat_id])
  assert.deepEqual(editor.state.value.draft.hat_bindings.owl, wizard)
  assert.equal(editor.dirty.value, false)
})

test('an external change cannot overwrite a local privacy-only draft', async t => {
  const { editor, initial } = await setup(t, { target: { supports_privacy: true } })
  await editor.open()
  editor.toggle('fox')
  assert.equal(await editor.save(), true)
  editor.togglePrivacy('chef', 'fox', true)
  globalThis.__chefApi.diyChefOpen = async () => ({ status: 'ready', candidates: [initial.target], snapshot: {
    ...initial, source: { ...initial.source, revision: 'external-privacy' }, selection: { ...initial.selection, private_chef_ids: ['owl'] },
  } })
  globalThis.__chefFilesEvent({ target_id: 'target', generation: 7, resources_changed: false })
  await tick()
  assert.equal(editor.canSave.value, false)
  assert.equal(editor.error.value, 'diychef.conflict')
  assert.deepEqual(editor.state.value.draft.private_chef_ids, ['fox'])
})

test('privacy locks use native named buttons and isolate card gestures', () => {
  const read = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')
  const lock = read('components/diychef/PrivacyLock.vue')
  for (const binding of ['<button', 'type=', ':aria-pressed=', ':aria-label=', '@pointerdown.stop', '@click.stop', '@dragstart.stop.prevent']) {
    assert.ok(lock.includes(binding), binding)
  }
  assert.ok(read('composables/useChefSelection.ts').includes('.chef-privacy-control, .chef-section-heading'))
  assert.ok(read('components/diychef/HatPicker.vue').includes('supportsPrivacy && privacyHats.has(hat.id)'))
  assert.ok(read('components/diychef/HatDialog.vue').includes('apply(false)'))
  assert.ok(read('components/diychef/HatDialog.vue').includes('diychef.hatSinglePrivacyHint'))
  assert.ok(read('views/DiyChefView.vue').includes('diychef.privacyUnsupportedVersion'))
})

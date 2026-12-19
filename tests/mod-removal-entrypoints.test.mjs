import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks, stripTypeScriptTypes } from 'node:module'
import test from 'node:test'
import { parse } from '@vue/compiler-sfc'
import ts from 'typescript'

registerHooks({
  resolve(specifier, context, next) {
    if (specifier === 'naive-ui') return { url: 'mod-removal:dialog', shortCircuit: true }
    if (specifier.startsWith('.') && !/\.[cm]?[jt]s$/.test(specifier)) {
      try { return next(`${specifier}.ts`, context) } catch { /* normal resolution */ }
    }
    return next(specifier, context)
  },
  load(url, context, next) {
    const modules = {
      'mod-removal:dialog': 'export const useDialog = () => globalThis.__modRemovalBoundary.dialog',
      '/src/services/tauri.ts': 'export const api = { uninstallLocalMod: (...args) => globalThis.__modRemovalBoundary.uninstall(...args) }',
      '/src/useNotify.ts': 'export const useNotify = () => globalThis.__modRemovalBoundary.notices',
      '/src/i18n.ts': 'export const t = key => key',
      '/src/locale/backend.ts': 'export const translateBackendMessage = value => value ?? ""; export const backendMessageOf = error => String(error)',
    }
    for (const [suffix, source] of Object.entries(modules)) {
      if (url.endsWith(suffix)) return { format: 'module', shortCircuit: true, source }
    }
    return next(url, context)
  },
})

const { useModRemoval } = await import('../src/composables/useModRemoval.ts')
const { conflictRepairStatus } = await import('../src/modRelations.ts')
const { isReplacementRepository, updateRepositoryForMod } = await import('../src/modStatus.ts')
const { modUpdateVerdict } = await import('../src/statusTags.ts')
const { statusActionFor } = await import('../src/statusActions.ts')
const { descriptor } = parse(readFileSync(new URL('../src/views/ModsLocalView.vue', import.meta.url), 'utf8'))
const script = descriptor.scriptSetup.content
const ast = ts.createSourceFile('ModsLocalView.ts', script, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
const names = ['bindingRepositoryId', 'actionContext', 'cardAction', 'packageAction', 'packageRelations',
  'runCardAction', 'removeOlderCopy', 'removeCardMod', 'runPackageAction']
const functions = names.map(name => {
  const statement = ast.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === name)
  assert.ok(statement, `production handler ${name} must exist`)
  return statement.getText(ast)
})
const removal = ast.statements.find(node => ts.isVariableStatement(node) && node.declarationList.declarations.some(declaration =>
  ts.isCallExpression(declaration.initializer) && declaration.initializer.expression.getText(ast) === 'useModRemoval'))
assert.ok(removal, 'page must configure its removal through the shared composable')
const createActions = new Function('environment', `${stripTypeScriptTypes(`
  const { t, useModRemoval, blockModOperation, deleteConfirm, modTitle, busy, load,
    statusActionFor, isReplacementRepository, updateRepositoryForMod, modUpdateVerdict, conflictRepairStatus, repositories, relationsByDll,
    previewModRepository, refreshModRepository } = environment
  ${removal.getText(ast)}
  ${functions.join('\n')}
`)}\nreturn { runCardAction, removeCardMod, runPackageAction }`)

const mod = name => ({ name, guid: `test.${name}`, dll_file: `${name}.dll`, version: '1.0.0', enabled: true,
  version_source: 'plugin', update_available: false, duplicate_guid: false, status: 'installed', labels: [] })
function setup({ responses = [{ ok: true, message: '' }], blocked = false } = {}) {
  const target = mod('Target'), dialogs = [], calls = [], notices = [], events = [], busy = { value: {} }
  const state = { blocked, refreshes: 0 }
  const boundary = {
    dialog: { warning(options) { const dialog = { ...options }; dialogs.push(dialog); return dialog } },
    notices: Object.fromEntries(['success', 'error'].map(kind => [kind, message => notices.push([kind, message])])),
    async uninstall(...args) {
      calls.push(args); events.push({ dll: args[0], busy: { ...busy.value } })
      const response = responses[calls.length - 1]
      if (response instanceof Error) throw response
      assert.ok(response, 'an unexpected additional uninstall must fail')
      return response
    },
  }
  globalThis.__modRemovalBoundary = boundary
  const actions = createActions({
    t: key => key, useModRemoval, statusActionFor, isReplacementRepository, updateRepositoryForMod, modUpdateVerdict, conflictRepairStatus, busy,
    blockModOperation: () => state.blocked,
    deleteConfirm: { value: { body: name => `Remove ${name}?`, action: 'Move to recycle bin', done: 'Moved to recycle bin' } },
    modTitle: target => target.name, load: async () => { state.refreshes++ },
    repositories: { value: [] }, relationsByDll: { value: {} },
    previewModRepository: () => assert.fail('removal must not install'),
    refreshModRepository: () => assert.fail('removal must not refresh an unrelated repository'),
  })
  return { ...actions, target, dialogs, calls, notices, events, busy, state }
}

const olderFastInit = guid => ({ ...mod('FastInit'), version: '1.3', guid,
  dll_file: 'BepInEx/plugins/FastInit 1.3/DIYLevelFastInit.dll', duplicate_cleanup_available: true,
  labels: ['duplicate_lower_version', 'duplicate', 'update_available'], status: 'duplicate_lower_version' })

test('older duplicate shortcuts preserve the clicked physical DLL through both confirmations', async () => {
  for (const guid of ['oc2.diylevel.fastinit', 'yang.oc2.diylevel.fastinit']) {
    const f = setup({ responses: [{ ok: false, requires_confirmation: true, message: 'Confirm unmanaged DLL' }, { ok: true }] })
    const old = olderFastInit(guid)
    f.runCardAction(old)
    assert.equal(f.dialogs[0].title, 'modsLocal.uninstallOlderCopy')
    assert.equal(f.dialogs[0].content, `Remove FastInit 1.3? modsLocal.keepNewerCopy\n${old.dll_file}`)
    assert.deepEqual(f.calls, [])
    await f.dialogs[0].onPositiveClick()
    assert.deepEqual(f.calls, [[old.dll_file, false, true]])
    assert.equal(f.dialogs[1].content, 'Confirm unmanaged DLL')
    await f.dialogs[1].onPositiveClick()
    assert.deepEqual(f.calls, [[old.dll_file, false, true], [old.dll_file, true, true]])
  }
})

test('duplicate cleanup never turns an aggregated label or a package warning into package deletion', async () => {
  const f = setup({ responses: [{ ok: false, requires_package_confirmation: true, message: 'Package warning' }] })
  const old = olderFastInit('oc2.diylevel.fastinit')
  f.runPackageAction({ mods: [old, f.target], coreMods: [f.target], statuses: [{ key: 'duplicate_lower_version' }] })
  assert.deepEqual(f.dialogs, [])
  f.runCardAction(old)
  await f.dialogs[0].onPositiveClick()
  assert.deepEqual(f.calls, [[old.dll_file, false, true]])
  assert.equal(f.dialogs.length, 1)
  assert.deepEqual(f.notices, [['error', 'Package warning']])
})

test('manual removal confirms and refreshes the clicked InstalledMod', async () => {
  const fixture = setup(), { target, dialogs, calls, busy, events, notices, state } = fixture
  fixture.removeCardMod(target)
  assert.equal(dialogs.length, 1)
  assert.equal(dialogs[0].content, `Remove ${target.name}?`)
  assert.equal(dialogs[0].positiveText, 'Move to recycle bin')
  assert.deepEqual(calls, [], 'opening confirmation must not uninstall')
  assert.equal(state.refreshes, 0)
  await dialogs[0].onPositiveClick()
  assert.deepEqual(calls, [[target.dll_file]])
  assert.deepEqual(events, [{ dll: target.dll_file, busy: { [target.dll_file]: true } }])
  assert.deepEqual(busy.value, {})
  assert.equal(dialogs[0].loading, true)
  assert.equal(dialogs[0].negativeButtonProps.disabled, true)
  assert.equal(state.refreshes, 1)
  assert.deepEqual(notices, [['success', 'Moved to recycle bin']])
})

test('cancelling manual removal leaves the MOD and dashboard untouched', () => {
  const fixture = setup()
  fixture.removeCardMod(fixture.target)
  fixture.dialogs[0].onNegativeClick?.()
  assert.deepEqual(fixture.calls, []); assert.deepEqual(fixture.busy.value, {}); assert.equal(fixture.state.refreshes, 0)
})

test('running game blocks both opening and confirming manual removal', async () => {
  const fixture = setup({ blocked: true })
  fixture.removeCardMod(fixture.target)
  assert.equal(fixture.dialogs.length, 0); assert.deepEqual(fixture.calls, [])
  fixture.state.blocked = false
  fixture.removeCardMod(fixture.target)
  fixture.state.blocked = true
  assert.equal(await fixture.dialogs[0].onPositiveClick(), false)
  assert.deepEqual(fixture.calls, []); assert.deepEqual(fixture.busy.value, {}); assert.equal(fixture.state.refreshes, 0)
})

const unmanaged = {
  ok: false, requires_confirmation: true, requires_package_confirmation: false,
  message: 'mods.unmanagedConfirmation', package_mod_names: [],
}
const bundled = {
  ok: false, requires_confirmation: false, requires_package_confirmation: true,
  message: 'mods.packageConfirmation', package_mod_names: ['Shared'],
}

for (const warning of [unmanaged, bundled]) test(`${warning.message} confirms the correct scope and retries the clicked DLL`, async () => {
  const fixture = setup({ responses: [warning, { ok: true, message: 'Removed' }] })
  fixture.removeCardMod(fixture.target)
  await fixture.dialogs[0].onPositiveClick()
  assert.deepEqual(fixture.calls, [['Target.dll']]); assert.equal(fixture.dialogs.length, 2)
  const second = fixture.dialogs[1]
  if (warning === unmanaged) {
    assert.equal(second.title, 'modsLocal.deleteMod')
    assert.equal(second.content, 'mods.unmanagedConfirmation')
    assert.equal(second.positiveText, fixture.dialogs[0].positiveText)
  } else {
    assert.equal(second.title, 'modsLocal.thisModBelongsToAPackage')
    assert.equal(second.content, 'modsLocal.itSharesAPackageWithModsDeleteThemTogether')
    assert.equal(second.positiveText, 'modsLocal.deletePackage')
  }
  fixture.state.blocked = true
  assert.equal(await second.onPositiveClick(), false)
  assert.deepEqual(fixture.calls, [['Target.dll']], 'starting the game before confirmation still blocks')
  fixture.state.blocked = false
  await second.onPositiveClick()
  assert.deepEqual(fixture.calls, [['Target.dll'], ['Target.dll', true]])
  assert.equal(second.loading, true)
  assert.equal(fixture.state.refreshes, 2, 'both completed attempts use the existing dashboard reload')
  assert.deepEqual(fixture.notices, [['success', 'Removed']])
})

for (const warning of [unmanaged, bundled]) test(`cancelling ${warning.message} never grants allow_unmanaged`, async () => {
  const fixture = setup({ responses: [warning] })
  fixture.removeCardMod(fixture.target)
  await fixture.dialogs[0].onPositiveClick()
  fixture.dialogs[1].onNegativeClick?.()
  assert.deepEqual(fixture.calls, [['Target.dll']]); assert.equal(fixture.state.refreshes, 1)
})

test('a package warning without a member list uses the backend text instead of claiming zero peers', async () => {
  const fixture = setup({ responses: [{ ...bundled, package_mod_names: undefined }] })
  fixture.removeCardMod(fixture.target)
  await fixture.dialogs[0].onPositiveClick()
  assert.equal(fixture.dialogs[1].content, 'mods.packageConfirmation')
  assert.deepEqual(fixture.calls, [['Target.dll']])
})

test('an uninstall error releases the clicked MOD busy state and reports the error', async () => {
  const fixture = setup({ responses: [new Error('backend refused')] })
  fixture.removeCardMod(fixture.target)
  await fixture.dialogs[0].onPositiveClick()
  assert.deepEqual(fixture.calls, [['Target.dll']]); assert.deepEqual(fixture.busy.value, {})
  assert.equal(fixture.state.refreshes, 0); assert.deepEqual(fixture.notices, [['error', 'Error: backend refused']])
})

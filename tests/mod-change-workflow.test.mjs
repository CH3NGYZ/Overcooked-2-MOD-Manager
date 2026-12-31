import assert from 'node:assert/strict'
import test from 'node:test'
import { createChangeWorkflow } from '../src/modChanges/workflow.ts'

const plan = (id = 'plan-1', extra = {}) => ({ plan_id: id, status: 'ready', actions: [], evaluations: [],
  blockers: [], impacts: [], roots: [{ node_id: 'mod:owner', label: 'Owner', tag: 'v1' }], nodes: [], install_notes: [], prepared: false, ...extra })
const request = { roots: [{ node_id: 'mod:owner', candidate_id: 'release:owner:v1', enabled: true }] }
const manualRequest = { roots: [{ node_id: 'mod:owner', enabled: true }] }
const deferred = () => { let resolve, reject; const promise = new Promise((yes, no) => { resolve = yes; reject = no }); return { promise, resolve, reject } }
const tick = () => new Promise(resolve => setImmediate(resolve))
const rootInstall = { node_id: 'mod:owner', kind: 'install', to_candidate_id: 'release:owner:v1' }
const dependency = (id, owner, kind = 'install') => ({
  node_id: id, kind, to_candidate_id: `${id}:candidate`,
  from_candidate_id: kind === 'install' ? null : `${id}:candidate`,
  reason_details: [{ kind: 'required_by', related_node_ids: [owner] }],
})
function fixture(overrides = {}) {
  const calls = [], states = []
  const backend = {
    plan: async value => { calls.push(['plan', value]); return plan() },
    prepare: async id => { calls.push(['prepare', id]); return plan(id, { prepared: true }) },
    execute: async (...args) => { calls.push(['execute', ...args]); return { ok: true, message: 'modChanges.completed' } },
    cancel: async id => { calls.push(['cancel', id]) }, ...overrides,
  }
  const workflow = createChangeWorkflow(backend, value => states.push(value))
  return { ...workflow, calls, states, get state() { return states.at(-1) } }
}

test('one confirmation still applies a plan whose actions need no package', async () => {
  const f = fixture(), pending = f.run(manualRequest)
  await tick()
  assert.equal(f.state.phase, 'confirming')
  assert.deepEqual(f.calls, [['plan', manualRequest]])
  await f.confirm()
  assert.deepEqual(await pending, { ok: true, message: 'modChanges.completed' })
  assert.deepEqual(f.calls.map(call => call[0]), ['plan', 'prepare', 'execute'])
  assert.deepEqual(f.calls[2], ['execute', 'plan-1'])
  assert.equal(f.state, null)
})

const mapRequest = { roots: [], map_import: { zip_path: 'cache/map.zip', download_id: 'receipt', selected: ['Map'],
  origin: { repository_id: 'source', mapset_version: 'v2' } } }

test('map waits for the requested direct and transitive Release, then prepares once and still requires confirmation', async () => {
  const gates = { direct: deferred(), transitive: deferred() }, refreshes = [], calls = []
  let plans = 0
  const f = fixture({ prepare: async id => { calls.push(['prepare', id]); return plan(id, { prepared: true, replan_scope: 'same' }) }, plan: async request => {
    assert.deepEqual(request, mapRequest)
    calls.push(['plan', ++plans])
    const next = { 1: 'direct', 2: 'transitive' }[plans]
    return plan(`map-${plans}`, { replan_scope: 'same', ...(next ? { status: 'incomplete', dependency_refresh: [next] } : {}) })
  } })
  const pending = f.run(mapRequest, false, id => { refreshes.push(id); return gates[id].promise })
  await tick()
  assert.deepEqual(refreshes, ['direct'])
  assert.equal(f.state.waitingRelease, true)
  assert.deepEqual(f.calls, [['cancel', 'map-1']])
  gates.direct.resolve(null)
  await tick()
  assert.deepEqual(refreshes, ['direct', 'transitive'])
  assert.equal(f.state.waitingRelease, true)
  await f.confirm()
  gates.transitive.resolve(null)
  await tick()
  assert.deepEqual(calls, [['plan', 1], ['plan', 2], ['plan', 3], ['prepare', 'map-3']])
  assert.deepEqual(f.calls, [['cancel', 'map-1'], ['cancel', 'map-2']])
  assert.equal(f.state.phase, 'reconfirming')
  await Promise.all([f.confirm(), f.confirm()])
  assert.equal((await pending).ok, true)
  assert.deepEqual(f.calls.filter(([operation]) => operation === 'execute'), [['execute', 'map-3']])
})

for (const [label, refreshError, terminal] of [
  ['failed refresh', 'Release request failed', 'failed'],
  ['no compatible Release', null, 'confirming'],
]) {
  test(`map distinguishes ${label} without repeating the refresh`, async () => {
    let count = 0, plans = 0
    const f = fixture({ plan: async () => plan(`map-${++plans}`, { status: 'incomplete', dependency_refresh: ['dep'] }) })
    const pending = f.run(mapRequest, false, async () => { count++; return refreshError })
    await tick()
    assert.equal(plans, 2)
    assert.equal(count, 1)
    assert.equal(f.state.phase, terminal)
    assert.equal(f.state.error, refreshError)
    assert.ok(!f.calls.some(([operation]) => operation === 'prepare'))
    await f.cancel()
    assert.equal(await pending, null)
  })
}

test('cancelled map refresh cannot replan or prepare after the exact requested repo finishes', async () => {
  const gate = deferred()
  let plans = 0, signal
  const f = fixture({ plan: async () => plan(`map-${++plans}`, { status: 'incomplete', dependency_refresh: ['dep'] }) })
  const pending = f.run(mapRequest, false, (_, abortSignal) => { signal = abortSignal; return gate.promise })
  await tick()
  await f.cancel()
  assert.equal(signal.aborted, true)
  gate.resolve(null)
  assert.equal(await pending, null)
  assert.equal(plans, 1)
  assert.deepEqual(f.calls, [['cancel', 'map-1']])
})

const recoveryConflict = [{ transaction_id: 'old-transaction', paths: ['BepInEx/plugins/Owner.dll'] }]

test('a prepared package with a recovery conflict never executes automatically or through ordinary confirm', async () => {
  const final = plan('verified', { prepared: true, actions: [rootInstall], recovery_conflicts: recoveryConflict, recovery_approval: 'bound-proof',
    install_notes: [{ id: 'note' }] })
  const fixtureState = fixture({ prepare: async () => final })
  const pending = fixtureState.run(request)
  await tick()
  assert.equal(fixtureState.state.phase, 'reconfirming')
  assert.equal(fixtureState.state.noteOnlyReview, undefined)
  await fixtureState.confirm()
  await fixtureState.confirmRecovery('wrong-plan', 'bound-proof')
  await fixtureState.confirmRecovery('verified', 'old-proof')
  assert.equal(fixtureState.calls.some(call => call[0] === 'execute'), false)
  await Promise.all([fixtureState.confirmRecovery('verified', 'bound-proof'), fixtureState.confirmRecovery('verified', 'bound-proof')])
  assert.equal((await pending).ok, true)
  assert.deepEqual(fixtureState.calls.filter(call => call[0] === 'execute'), [['execute', 'verified', 'bound-proof']])
})

test('recovery conflict found by preparation exposes an otherwise silent switch and is not written without a proof', async () => {
  const switchRequest = { roots: [{ node_id: 'mod:owner', enabled: false }], toggle_scope: 'package' }
  const switchPlan = plan('switch', { actions: [{ node_id: 'mod:owner', kind: 'disable', from_candidate_id: 'one', to_candidate_id: 'one' }],
    nodes: [{ node_id: 'mod:owner', kind: 'mod', dll_files: ['Owner.dll'] }] })
  const fixtureState = fixture({ plan: async () => switchPlan,
    prepare: async () => ({ ...switchPlan, prepared: true, recovery_conflicts: recoveryConflict }) })
  const pending = fixtureState.run(switchRequest)
  await tick()
  assert.equal(fixtureState.state.phase, 'reconfirming')
  assert.equal(!!fixtureState.state.silent, false)
  await fixtureState.confirm()
  await fixtureState.confirmRecovery('switch', 'untrusted')
  assert.equal(fixtureState.calls.some(call => call[0] === 'execute'), false)
  await fixtureState.cancel()
  assert.equal(await pending, null)
})

test('retry recalculates a recovery approval and cancellation cannot reuse it', async () => {
  const scope = 'same-game'
  let preparationCount = 0
  const attempts = []
  const fixtureState = fixture({ plan: async () => plan('initial', { replan_scope: scope }),
    prepare: async () => {
      const revision = ++preparationCount
      return plan(`prepared-${revision}`, { prepared: true, replan_scope: scope, actions: [rootInstall],
        recovery_conflicts: recoveryConflict, recovery_approval: `approval-${revision}` })
    },
    execute: async (...args) => {
      attempts.push(args)
      return { ok: false, message: 'modChanges.recoveryConflictChanged' }
    },
  })
  const pending = fixtureState.run(request)
  await tick()
  await fixtureState.confirmRecovery('prepared-1', 'approval-1')
  assert.equal(fixtureState.state.phase, 'failed')
  await fixtureState.retry()
  assert.equal(fixtureState.state.phase, 'reconfirming')
  await fixtureState.confirmRecovery('prepared-1', 'approval-1')
  await fixtureState.confirmRecovery('prepared-2', 'approval-1')
  await fixtureState.cancel()
  await fixtureState.confirmRecovery('prepared-2', 'approval-2')
  assert.equal(await pending, null)
  assert.deepEqual(attempts, [['prepared-1', 'approval-1']])
})

test('a new game root invalidates even the visible recovery approval before a click can apply', async () => {
  const ready = plan('current', { prepared: true, recovery_conflicts: recoveryConflict, recovery_approval: 'old-root-proof' })
  const fixtureState = fixture({ plan: async () => ready })
  const pending = fixtureState.run(manualRequest)
  await tick()
  assert.equal(fixtureState.state.phase, 'reconfirming')
  fixtureState.invalidateRecoveryApproval()
  assert.equal(fixtureState.state.phase, 'failed')
  assert.equal(fixtureState.state.error, 'modChanges.targetChanged')
  await fixtureState.confirmRecovery('current', 'old-root-proof')
  assert.equal(fixtureState.calls.some(call => call[0] === 'execute'), false)
  await fixtureState.cancel()
  assert.equal(await pending, null)
})

for (const error of ['modChanges.recoveryRequired', 'modChanges.recoveryChanged']) {
  test(`a ${error} blocker stays read-only and allows explicit replan`, async () => {
    let plans = 0
    const fixtureState = fixture({ plan: async () => ++plans === 1 ? plan('blocked', { status: 'unsatisfiable', blockers: [{ code: error }] }) : plan('new') })
    const pending = fixtureState.run(manualRequest)
    await tick()
    await fixtureState.confirm()
    assert.equal(fixtureState.calls.length, 0)
    await fixtureState.retry()
    assert.equal(fixtureState.state.phase, 'confirming')
    assert.equal(fixtureState.state.plan.plan_id, 'new')
    assert.deepEqual(fixtureState.calls, [['cancel', 'blocked']])
    await fixtureState.cancel()
    assert.equal(await pending, null)
  })
}

test('exact install, upgrade, RAW and ordinary dependency repair apply without review', async () => {
  const dependencies = [dependency('mod:transitive', 'mod:dependency', 'enable'), dependency('mod:dependency', 'mod:owner')]
  const raw = { roots: [{ ...request.roots[0], candidate_id: 'raw:owner' }] }
  for (const [intent, rootActions] of [
    [request, [rootInstall]],
    [request, [{ ...rootInstall, kind: 'upgrade', from_candidate_id: 'installed:owner' }]],
    [raw, [{ ...rootInstall, to_candidate_id: 'raw:owner' }]],
    [{ repair_dependencies_of: 'mod:owner' }, []],
  ]) {
    const f = fixture({ prepare: async () => plan('verified', { prepared: true, actions: [...rootActions, ...dependencies],
      impacts: ['mod:owner', 'mod:dependency', 'mod:transitive'] }) })
    assert.equal((await f.run(intent)).ok, true)
    assert.deepEqual(f.calls, [['plan', intent], ['execute', 'verified']])
    assert.deepEqual(f.states.filter(Boolean).map(state => state.phase), ['planning', 'preparing', 'prepared', 'executing'])
  }
})

test('ordinary repair that is already satisfied executes the backend no-op', async () => {
  const f = fixture(), intent = { repair_dependencies_of: 'mod:owner' }
  assert.equal((await f.run(intent)).ok, true)
  assert.deepEqual(f.calls, [['plan', intent], ['prepare', 'plan-1'], ['execute', 'plan-1']])
})

test('repair from a conflict action asks for confirmation even if the prepared plan is routine', async () => {
  const intent = { repair_dependencies_of: 'mod:owner' }
  const action = dependency('mod:dependency', 'mod:owner', 'enable')
  for (const confirm of [false, true]) {
    const f = fixture({ prepare: async id => plan(id, { prepared: true, actions: [action] }) })
    const pending = f.run(intent, true)
    await tick()
    assert.equal(f.state.phase, 'reconfirming')
    assert.deepEqual(f.calls, [['plan', intent]])
    if (confirm) await f.confirm()
    else await f.cancel()
    assert.deepEqual(f.calls, [['plan', intent], [confirm ? 'execute' : 'cancel', 'plan-1']])
    assert.equal((await pending)?.ok, confirm ? true : undefined)
  }
})

test('routine repairs can reach a missing dependency through an unchanged compatible provider', async () => {
  const final = plan('verified', {
    prepared: true,
    actions: [dependency('mod:missing', 'mod:bridge')],
    evaluations: [{ node_id: 'mod:owner', runtime: [{ state: 'satisfied', relation: { kind: 'requires' }, targets: ['mod:bridge'] }] }],
    impacts: ['mod:owner', 'mod:missing'],
  })
  const f = fixture({ prepare: async () => final })
  assert.equal((await f.run({ repair_dependencies_of: 'mod:owner' })).ok, true)
  assert.deepEqual(f.calls.at(-1), ['execute', 'verified'])
})

test('high-impact and unproven actions get one final review', async () => {
  const outside = dependency('mod:outside', 'mod:unrelated')
  for (const extra of [
    { actions: [rootInstall, { ...dependency('mod:dependency', 'mod:owner'), kind: 'upgrade' }] },
    { actions: [rootInstall, { node_id: 'mod:dependent', kind: 'disable' }] },
    { actions: [{ ...rootInstall, to_candidate_id: 'release:owner:v2' }] },
    { actions: [rootInstall, outside] },
    { actions: [rootInstall, outside], evaluations: [{ node_id: 'mod:owner', runtime: [
      { state: 'satisfied', relation: { kind: 'requires' }, targets: ['mod:other', 'mod:unrelated'] },
    ] }] },
    { actions: [rootInstall, { ...outside, reason_details: [] }] },
    { actions: [rootInstall], impacts: ['mod:unexplained'] },
    { notices: ['modChanges.targetChanged'] },
    { install_notes: [{ id: 'new-note' }] },
    { untracked_overwrites: [{ node_id: 'mod:owner', path: 'loose.dll' }] },
    { retired_mod_copies: { 'mod:owner': [{ member_key: 'old-dll' }] } },
  ]) {
    const f = fixture({ prepare: async () => plan('verified', { prepared: true, actions: [rootInstall], ...extra }) })
    const pending = f.run(request)
    await tick()
    assert.equal(f.state.phase, 'reconfirming')
    assert.equal(f.state.applyReview, 'prepared')
    assert.deepEqual(f.calls, [['plan', request]])
    await f.cancel()
    assert.equal(await pending, null)
    assert.deepEqual(f.calls.at(-1), ['cancel', 'verified'])
  }
})

for (const [stalePhase, message] of [
  ['prepare', 'modChanges.inventoryChanged'],
  ['prepare', 'modChanges.targetChanged?path=BepInEx%2Fplugins%2FExample.dll'],
  ['execute', 'modChanges.inventoryChanged'],
  ['execute', 'modChanges.targetChanged'],
]) test(`refreshes ${stalePhase} ${message} once with the exact original asset`, async () => {
  const calls = [], ids = ['original', 'replanned'], scope = 'game/source/intent'
  let plans = 0
  const submitted = { roots: [{ ...request.roots[0], asset_name: 'exact.zip' }] }
  const f = fixture({
    plan: async value => { calls.push(structuredClone(value)); return plan(ids[plans++], { replan_scope: scope }) },
    prepare: async id => {
      if (id === ids[0] && stalePhase === 'prepare') throw new Error(message)
      return plan(id, { prepared: true, replan_scope: scope, actions: [rootInstall] })
    },
    execute: async id => {
      calls.push(id)
      return id === ids[0] && stalePhase === 'execute'
        ? { ok: false, message, replan_available: true } : { ok: true, message: '' }
    },
  })
  const pending = f.run(submitted)
  submitted.roots[0].asset_name = 'different.zip'
  await tick()
  assert.equal(f.state, null, 'a routine replan must not ask for another click')
  assert.equal((await pending).ok, true)
  const frozen = { roots: [{ ...request.roots[0], asset_name: 'exact.zip' }] }
  assert.deepEqual(calls, stalePhase === 'prepare' ? [frozen, frozen, 'replanned'] : [frozen, 'original', frozen, 'replanned'])
  assert.deepEqual(f.calls, [['cancel', 'original']])
})

test('a failed transaction closes the review, reports once, and allows a fresh install without replay', async () => {
  let attempts = 0
  const f = fixture({
    plan: async () => plan(`plan-${++attempts}`, { replan_scope: 'same' }),
    prepare: async id => plan(id, { prepared: true, replan_scope: 'same', actions: [rootInstall] }),
    execute: async id => {
      f.calls.push(['execute', id])
      return id === 'plan-1'
        ? { ok: false, message: 'modChanges.transactionApplyFailed' }
        : { ok: true, message: 'modChanges.completed' }
    },
    reportApplyFailure: () => {
      assert.equal(f.state, null, 'the workflow cannot keep the failed confirmation open')
      f.calls.push(['notify'])
    },
  })
  assert.equal(await f.run(request), null)
  assert.ok(f.states.every(state => state?.phase !== 'failed'))
  assert.deepEqual(f.calls, [['execute', 'plan-1'], ['notify']])
  await f.retry()
  assert.equal((await f.run(request)).ok, true)
  assert.deepEqual(f.calls, [['execute', 'plan-1'], ['notify'], ['execute', 'plan-2']])
})

test('a changed map destination is staged again only on explicit retry and confirmed before writing', async () => {
  const mapRequest = { roots: [], map_import: { zip_path: 'local.zip', selected: ['map'] } }
  const mapPlan = id => plan(id, { replan_scope: 'same', roots: [{ node_id: 'map:local' }],
    actions: [{ node_id: 'map:local', kind: 'replace' }] })
  let plans = 0
  const f = fixture({
    plan: async value => { f.calls.push(['plan', value]); return mapPlan(`map-${++plans}`) },
    prepare: async id => {
      f.calls.push(['prepare', id])
      if (id === 'map-1') throw new Error('modChanges.targetChanged')
      return { ...mapPlan(id), prepared: true }
    },
  })
  const pending = f.run(mapRequest)
  await tick()
  assert.equal(f.state.phase, 'failed')
  assert.match(f.state.error.message, /modChanges.targetChanged/)
  assert.deepEqual(f.calls, [['plan', mapRequest], ['prepare', 'map-1']])
  await f.retry()
  assert.equal(f.state.phase, 'reconfirming')
  assert.deepEqual(f.calls.slice(2), [['cancel', 'map-1'], ['plan', mapRequest], ['prepare', 'map-2']])
  await f.confirm()
  assert.equal((await pending).ok, true)
  assert.deepEqual(f.calls.at(-1), ['execute', 'map-2'])
})

test('the one automatic refresh is shared by prepare and execute', async () => {
  let attempts = 0
  const f = fixture({
    plan: async () => plan(`plan-${++attempts}`, { replan_scope: 'same' }),
    prepare: async id => {
      if (id === 'plan-1') throw new Error('modChanges.targetChanged')
      return plan(id, { prepared: true, replan_scope: 'same', actions: [rootInstall] })
    },
    execute: async id => {
      f.calls.push(['execute', id])
      return { ok: false, message: 'modChanges.inventoryChanged', replan_available: true }
    },
  })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'failed')
  assert.equal(attempts, 2)
  assert.deepEqual(f.calls, [['cancel', 'plan-1'], ['execute', 'plan-2']])
  await f.cancel(); assert.equal(await pending, null)
})

test('cancelling an automatic refresh while old staging is released does not replace a newer request', async () => {
  const releasing = deferred(), submitted = []
  const f = fixture({
    plan: async input => { submitted.push(input); return plan(input === submitted[0] ? 'original' : 'newer', { replan_scope: 'same' }) },
    prepare: async () => { throw new Error('modChanges.targetChanged') },
    cancel: async id => { f.calls.push(['cancel', id]); if (id === 'original') await releasing.promise },
  })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'planning')
  await assert.rejects(f.run(manualRequest), /modChanges.busy/)
  await f.cancel()
  const newer = f.run(manualRequest)
  await tick()
  releasing.resolve()
  assert.equal(await pending, null)
  assert.deepEqual(submitted, [request, manualRequest])
  assert.equal(f.state.phase, 'confirming')
  assert.equal(f.state.plan.plan_id, 'newer')
  await f.cancel(); assert.equal(await newer, null)
})

test('a safe stale reply replans a recovered conflict without carrying its approval', async () => {
  let attempts = 0
  const f = fixture({
    plan: async () => plan(`plan-${++attempts}`, { replan_scope: 'same' }),
    prepare: async id => plan(id, { prepared: true, replan_scope: 'same', actions: [rootInstall],
      recovery_conflicts: recoveryConflict, recovery_approval: `${id}-proof` }),
    execute: async (...args) => {
      f.calls.push(['execute', ...args])
      return args[0] === 'plan-1' ? { ok: false, message: 'modChanges.targetChanged', replan_available: true }
        : { ok: true, message: '' }
    },
  })
  const pending = f.run(request)
  await tick()
  await f.confirmRecovery('plan-1', 'plan-1-proof')
  assert.equal(f.state.phase, 'reconfirming')
  assert.equal(f.state.plan.plan_id, 'plan-2')
  await f.confirm()
  await f.confirmRecovery('plan-2', 'plan-1-proof')
  assert.deepEqual(f.calls, [['execute', 'plan-1', 'plan-1-proof'], ['cancel', 'plan-1']])
  await Promise.all([f.confirmRecovery('plan-2', 'plan-2-proof'), f.confirmRecovery('plan-2', 'plan-2-proof')])
  assert.equal((await pending).ok, true)
  assert.deepEqual(f.calls.at(-1), ['execute', 'plan-2', 'plan-2-proof'])
  assert.equal(f.calls.filter(([method]) => method === 'execute').length, 2)
})

for (const change of ['new-upgrade', 'different-version', 'different-candidate', 'different-files', 'same-upgrade']) {
  test(`automatic replanning reviews an upgrade only when its installed target changed: ${change}`, async () => {
    const upgrade = { ...rootInstall, kind: 'upgrade', from_candidate_id: 'installed:owner', from_tag: 'v0.9', to_tag: 'v1' }
    const beforeAction = change === 'new-upgrade' ? rootInstall : upgrade
    const afterAction = change === 'different-version' ? { ...upgrade, from_tag: 'v0.8' }
      : change === 'different-candidate' ? { ...upgrade, from_candidate_id: 'installed:other' } : upgrade
    const beforePath = 'BepInEx/plugins/Owner/Main.dll'
    const afterPath = change === 'different-files' ? 'BepInEx/plugins/NewOwner/Main.dll' : beforePath
    const helperPath = 'BepInEx/plugins/Owner/Helper.dll'
    const installed = (dll_files) => ({ node_id: 'mod:owner', kind: 'mod', dll_files })
    const beforeNodes = [installed(change === 'new-upgrade' ? [] : [beforePath, helperPath])]
    const afterNodes = [installed([helperPath, afterPath])]
    const tentative = change === 'different-files' ? beforeNodes : afterNodes
    let plans = 0
    const f = fixture({
      plan: async () => ++plans === 1
        ? plan('original', { replan_scope: 'same', actions: [beforeAction], nodes: beforeNodes })
        : plan('fresh', { replan_scope: 'same', actions: [afterAction], nodes: tentative }),
      prepare: async id => {
        if (id === 'original') throw new Error('modChanges.inventoryChanged')
        return plan(id, { prepared: true, replan_scope: 'same', actions: [afterAction], nodes: afterNodes })
      },
    })
    const pending = f.run(request)
    await tick()
    if (change !== 'same-upgrade') {
      assert.equal(f.state?.phase, 'reconfirming')
      assert.equal(f.state.plan.actions[0].kind, 'upgrade')
      assert.deepEqual(f.calls, [['cancel', 'original']])
      await f.confirm()
    }
    assert.equal((await pending).ok, true)
    assert.deepEqual(f.calls, [['cancel', 'original'], ['execute', 'fresh']])
  })
}

for (const [tag, previous, fresh, refreshes] of [
  ['modChanges.inventoryChanged', 'same', 'same', true],
  ['modChanges.inventoryChanged', undefined, 'same', false],
  ['modChanges.inventoryChanged', 'same', undefined, true],
  ['modChanges.inventoryChanged', 'old', 'new', true],
  ['modChanges.targetChanged', 'same', 'same', true],
  ['modChanges.recoveryRequired', 'same', 'same', false],
  ['download.cancelled', 'same', 'same', false],
]) test(`bounded refresh when ${tag} with ${previous} -> ${fresh}`, async () => {
  let plans = 0, prepares = 0
  const f = fixture({
    plan: async () => ++plans === 1 ? plan('original', { replan_scope: previous }) : plan('replanned', { replan_scope: fresh }),
    prepare: async () => { prepares++; throw new Error(tag) },
  })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'failed')
  assert.equal(plans, refreshes ? 2 : 1)
  assert.equal(prepares, refreshes && previous === fresh ? 2 : 1)
  assert.equal(f.calls.some(call => call[0] === 'execute'), false)
  await f.cancel(); assert.equal(await pending, null)
})

test('auto-replanning cancels the old plan and discards destructive consent', async () => {
  let plans = 0, executions = 0
  const f = fixture({
    plan: async () => plan(++plans === 1 ? 'original' : 'new', { replan_scope: 'same' }),
    prepare: async id => plan(id, { prepared: true, replan_scope: 'same', actions: [rootInstall],
      untracked_overwrites: [{ node_id: 'mod:owner', path: id === 'original' ? 'old.dll' : 'new.dll' }] }),
    execute: async () => ({ ok: ++executions > 1, message: 'modChanges.inventoryChanged', replan_available: true }),
  })
  const pending = f.run(request)
  await tick()
  await f.confirm()
  assert.equal(f.state.phase, 'reconfirming')
  assert.equal(f.state.plan.plan_id, 'new')
  assert.equal(f.state.plan.untracked_overwrites[0].path, 'new.dll')
  assert.equal(executions, 1)
  assert.deepEqual(f.calls, [['cancel', 'original']])
  await f.confirm()
  assert.equal((await pending).ok, true)
})

test('update operation gate prevents package work across preparation', async () => {
  let blocked = true
  const f = fixture({ operationsBlocked: () => blocked,
    prepare: async id => { blocked = true; return plan(id, { prepared: true, actions: [rootInstall] }) } })
  await assert.rejects(f.run(request), /update.inProgress/)
  blocked = false
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'failed')
  assert.equal(f.state.error.message, 'update.inProgress')
  assert.deepEqual(f.calls, [['plan', request]])
  await f.cancel(); assert.equal(await pending, null)
})

for (const kind of ['downgrade', 'replace']) test(`exact ${kind} gets one confirmation after preparation`, async () => {
  const presentation = deferred(), actions = [{ node_id: 'mod:owner', kind, to_candidate_id: request.roots[0].candidate_id }]
  const f = fixture({ plan: async () => plan('same', { actions }),
    prepare: async () => plan('same', { actions, prepared: true }), presentPrepared: () => presentation.promise })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'prepared')
  await f.confirm()
  await f.cancel()
  assert.equal(f.state.phase, 'prepared')
  assert.deepEqual(f.calls, [])
  presentation.resolve()
  await tick()
  assert.equal(f.state.phase, 'reconfirming')
  assert.equal(f.state.applyReview, 'prepared')
  assert.equal(f.state.plan.plan_id, 'same')
  assert.deepEqual(f.calls, [])
  await f.confirm()
  assert.equal((await pending).ok, true)
  assert.deepEqual(f.calls, [['execute', 'same']])
})

test('a prepared local preview or staged ZIP can be cancelled without writing', async () => {
  for (const [request, node_id] of [
    [{ roots: [{ node_id: 'preview:payload', enabled: true }] }, 'preview:payload'],
    [{ roots: [], map_import: { zip_path: 'local.zip', selected: ['map'] } }, 'map:local'],
  ]) {
    const actions = [{ node_id, kind: 'replace' }]
    const f = fixture({ plan: async () => plan('unchanged', { actions, prepared: true }) })
    const pending = f.run(request)
    await tick()
    assert.equal(f.state.phase, 'reconfirming')
    assert(f.states.some(state => state?.phase === 'prepared'))
    assert.deepEqual(f.calls, [])
    await f.cancel(); assert.equal(await pending, null)
    assert.deepEqual(f.calls, [['cancel', 'unchanged']])
  }
})

test('changed downloaded content requires one confirmation of the actual downgrade', async () => {
  const f = fixture({ prepare: async () => plan('verified-2', { prepared: true,
    actions: [{ node_id: 'mod:dependency', kind: 'downgrade', to_tag: 'v2' }] }) })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'reconfirming')
  assert.equal(f.state.plan.plan_id, 'verified-2')
  assert.equal(f.calls.some(call => call[0] === 'execute'), false)
  await f.confirm(); await pending
  assert.deepEqual(f.calls.filter(call => call[0] === 'execute'), [['execute', 'verified-2']])
})

function toggle(kind, enabled, memberKey) {
  const id = `${kind}:owner`, candidate = `installed:${id}`
  const root = { node_id: id, enabled, ...(memberKey ? { member_key: memberKey } : {}) }
  const node = { node_id: id, kind, dll_files: kind === 'mod' ? ['Owner.dll'] : [],
    members: memberKey ? [{ key: memberKey, dll_file: 'Owner.dll' }] : [] }
  // A single DLL's physical enablement can appear as a node-level action.
  const action = { node_id: id, kind: enabled ? 'enable' : 'disable', member_key: null,
    from_candidate_id: candidate, to_candidate_id: candidate }
  return { request: { roots: [root], toggle_scope: { generation: 41, revision: 'scope-1' } },
    choice: plan('switch', { roots: [root], nodes: [node], actions: [action], impacts: [id] }) }
}

test('a single map or MOD switch commits silently through normal preparation', async () => {
  for (const [kind, enabled, member] of [['map', true], ['map', false], ['mod', false, 'owner-dll'], ['mod', true, 'owner-dll']]) {
    const { request, choice } = toggle(kind, enabled, member), checked = []
    const f = fixture({ plan: async () => choice, prepare: async id => { checked.push(id); return { ...choice, prepared: true } } })
    assert.equal((await f.run(request)).ok, true)
    assert.deepEqual(checked, ['switch'])
    assert.deepEqual(f.calls, [['execute', 'switch']])
    assert.deepEqual(f.states.filter(Boolean).map(state => [state.phase, state.silent]),
      [['planning', true], ['preparing', true], ['executing', true]])
  }
})

test('an extra dependency action, a different package member, a notice, or a blocker still opens review', async () => {
  const { request, choice } = toggle('mod', true, 'owner-dll')
  const [action] = choice.actions
  for (const plan of [
    { ...choice, actions: [action, { ...action, node_id: 'mod:dependent' }], impacts: ['mod:owner', 'mod:dependent'] },
    { ...choice, actions: [action, { ...action, kind: 'disable', node_id: 'mod:conflict' }], impacts: ['mod:owner', 'mod:conflict'] },
    { ...choice, actions: [{ ...action, member_key: 'different-dll' }] },
    { ...choice, notices: ['levelSet.localMapSourceConflict'] },
    { ...choice, status: 'incomplete', blockers: [{ code: 'search_exhausted' }] },
  ]) {
    const f = fixture({ plan: async () => plan }), pending = f.run(request)
    await tick()
    assert.equal(f.state.phase, 'confirming')
    assert.equal(f.state.silent, undefined)
    assert.deepEqual(f.calls, [])
    await f.cancel(); assert.equal(await pending, null)
  }
})

test('a silent switch cannot authorize extra changes discovered during preparation', async () => {
  const { request, choice } = toggle('map', true)
  const f = fixture({ plan: async () => choice, prepare: async () => ({ ...choice, plan_id: 'verified', prepared: true,
    actions: [...choice.actions, { node_id: 'mod:dependency', kind: 'enable' }], impacts: [...choice.impacts, 'mod:dependency'] }) })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'reconfirming')
  assert.equal(f.state.silent, undefined)
  assert.deepEqual(f.calls, [])
  await f.confirm(); assert.equal((await pending).ok, true)
  assert.deepEqual(f.calls, [['execute', 'verified']])
})

test('untracked replacements require approval even for the same plan with no package action', async () => {
  const { request, choice } = toggle('mod', true, 'owner-dll')
  const overwrites = [{ node_id: 'mod:owner', path: 'BepInEx/plugins/Owner.dll' }]
  for (const finalAction of ['cancel', 'confirm']) {
    const f = fixture({ plan: async () => choice, prepare: async id => {
      assert.equal(id, choice.plan_id)
      return { ...choice, prepared: true, untracked_overwrites: overwrites }
    } })
    const pending = f.run(request)
    await tick()
    assert.equal(f.state.phase, 'reconfirming')
    assert.equal(f.state.applyReview, 'prepared')
    assert.equal(f.state.silent, undefined)
    assert.deepEqual(f.state.plan.untracked_overwrites, overwrites)
    assert.deepEqual(f.calls, [])
    if (finalAction === 'cancel') {
      await f.cancel()
      assert.equal(await pending, null)
      assert.deepEqual(f.calls, [['cancel', choice.plan_id]])
    } else {
      await Promise.all([f.confirm(), f.confirm()])
      assert.equal((await pending).ok, true)
      assert.deepEqual(f.calls, [['execute', choice.plan_id]])
    }
  }
})

test('a failed direct switch displays its error and does not retry by itself', async () => {
  const { request, choice } = toggle('map', false)
  let calls = 0
  const f = fixture({ plan: async () => ({ ...choice, prepared: true }), execute: async () => {
    calls++
    return { ok: false, message: 'modChanges.targetChanged' }
  } })
  const pending = f.run(request)
  await tick()
  assert.equal(f.state.phase, 'failed')
  assert.equal(f.state.error, 'modChanges.targetChanged')
  assert.equal(f.state.silent, undefined)
  assert.equal(calls, 1)
  await f.cancel(); assert.equal(await pending, null)
})

test('a stale click scope stays attached on retry and never applies another context', async () => {
  const { request, choice } = toggle('map', false)
  const scopes = []
  const f = fixture({ plan: async value => {
    scopes.push(value.toggle_scope)
    if (value.toggle_scope) throw new Error('modChanges.targetChanged')
    return choice
  } })
  const pending = f.run(request)
  await tick(); await f.retry()
  assert.deepEqual(scopes, [request.toggle_scope, request.toggle_scope])
  assert.equal(f.state.phase, 'failed')
  assert.match(f.state.error.message, /modChanges.targetChanged/)
  assert.deepEqual(f.calls, [])
  await f.cancel(); assert.equal(await pending, null)
})

for (const status of ['unsatisfiable', 'incomplete']) test(`${status} plans cannot prepare or execute`, async () => {
  const f = fixture({ plan: async () => plan('blocked', { status, blockers: [{ code: 'relation_has_no_solution' }] }) })
  const pending = f.run(request)
  await tick(); await f.confirm()
  assert.equal(f.state.plan.status, status)
  assert.deepEqual(f.calls, [])
  await f.cancel(); assert.equal(await pending, null)
})

test('validation that becomes blocked never executes and leaves its explanation visible', async () => {
  const f = fixture({ prepare: async () => plan('blocked', { status: 'unsatisfiable', prepared: true,
    blockers: [{ code: 'root_ownership_unsafe', message: 'root_ownership_unsafe' }] }) })
  const pending = f.run(request)
  await tick(); await f.confirm(); await f.confirm()
  assert.equal(f.state.phase, 'reconfirming')
  assert.equal(f.state.plan.blockers[0].code, 'root_ownership_unsafe')
  assert.equal(f.calls.some(call => call[0] === 'execute'), false)
  await f.cancel(); await pending
})

test('cancelling planning closes immediately and cleans a late backend plan', async () => {
  const delayed = deferred(), f = fixture({ plan: () => delayed.promise }), pending = f.run(request)
  await f.cancel()
  assert.equal(f.state, null)
  delayed.resolve(plan('late'))
  assert.equal(await pending, null)
  assert.deepEqual(f.calls, [['cancel', 'late']])
})

test('preparing/executing cannot be cancelled and duplicate confirmations never run a second commit', async () => {
  const preparing = deferred(), executing = deferred()
  const f = fixture({ prepare: () => preparing.promise, execute: id => { f.calls.push(['execute', id]); return executing.promise } })
  const pending = f.run(request)
  await tick()
  const confirming = f.confirm()
  await f.cancel(); await f.confirm()
  assert.equal(f.state.phase, 'preparing')
  preparing.resolve(plan('plan-1', { prepared: true }))
  await tick(); await f.cancel(); await f.confirm()
  assert.equal(f.state.phase, 'executing')
  executing.resolve({ ok: true, message: '' })
  await confirming; await pending
  assert.deepEqual(f.calls.filter(call => call[0] === 'execute'), [['execute', 'plan-1']])
})

test('execution failure stays visible with no automatic retry or partial-row continuation', async () => {
  const f = fixture({ execute: async id => { f.calls.push(['execute', id]); return { ok: false, message: 'modChanges.recoveryRequired' } } })
  const pending = f.run(request)
  await tick(); await f.confirm(); await tick()
  assert.equal(f.state.phase, 'failed')
  assert.equal(f.state.error, 'modChanges.recoveryRequired')
  assert.deepEqual(f.calls.map(call => call[0]), ['plan', 'prepare', 'execute'])
  await f.cancel(); await pending
})

test('an old rejected plan cannot replace a newer request after cancellation', async () => {
  const old = deferred(); let count = 0
  const f = fixture({ plan: () => ++count === 1 ? old.promise : Promise.resolve(plan('new')) })
  const pendingOld = f.run(request)
  await f.cancel()
  const pendingNew = f.run(manualRequest)
  await tick(); old.reject(new Error('stale')); await pendingOld
  assert.equal(f.state.plan.plan_id, 'new')
  assert.equal(f.state.phase, 'confirming')
  await f.cancel(); await pendingNew
})

test('retry freezes the initial request, cleans failed preparation and requires a new confirmation', async () => {
  const submitted = { roots: [{ node_id: 'mod:owner', candidate_id: 'v1', enabled: true }] }
  let attempts = 0
  const f = fixture({
    plan: async value => { f.calls.push(['plan', value]); return plan('planned', { replan_scope: 'same' }) },
    prepare: async id => {
      if (!attempts++) throw new Error('download.failed')
      return plan(id, { prepared: true, replan_scope: 'same' })
    },
  })
  const pending = f.run(submitted)
  submitted.roots[0].candidate_id = 'different'
  await tick(); await f.confirm()
  assert.equal(f.state.phase, 'failed')
  await f.retry()
  assert.equal(f.state.phase, 'reconfirming')
  assert.deepEqual(f.calls.filter(call => call[0] === 'plan').at(-1)[1], { roots: [{ node_id: 'mod:owner', candidate_id: 'v1', enabled: true }] })
  assert.equal(f.calls.some(call => call[0] === 'execute'), false)
  assert.equal(f.calls.filter(call => call[0] === 'cancel').length, 1)
  await f.confirm(); assert.equal((await pending).ok, true)
})

test('manual retries cannot rebind a failed request to a changed target scope', async () => {
  let plans = 0
  const f = fixture({
    plan: async value => { f.calls.push(['plan', value]); return plans++ === 0
      ? plan('original', { replan_scope: 'game-a' }) : plan('other', { replan_scope: 'game-b' }) },
    prepare: async id => { f.calls.push(['prepare', id]); throw new Error('download.failed') },
  })
  const pending = f.run(request)
  await tick()
  await f.retry(); await f.retry(); await f.confirm()
  assert.equal(f.state.phase, 'failed')
  assert.equal(f.state.error, 'modChanges.targetChanged')
  assert.deepEqual(f.calls, [['plan', request], ['prepare', 'original'], ['cancel', 'original'],
    ['plan', request], ['cancel', 'other'], ['plan', request], ['cancel', 'other']])
  await f.cancel(); assert.equal(await pending, null)
})

test('cancelling a replan rejects its late progress and plan, without reviving the dialog', async () => {
  const delayed = deferred(); let plans = 0
  const f = fixture({ plan: async () => ++plans === 1 ? plan() : delayed.promise,
    prepare: async () => { throw new Error('network') } })
  const pending = f.run(request)
  await tick(); await f.confirm()
  const retrying = f.retry()
  await tick(); await f.cancel()
  delayed.resolve(plan('late-retry')); await retrying
  assert.equal(f.state, null); assert.equal(await pending, null)
  assert.deepEqual(f.calls.filter(call => call[0] === 'cancel').at(-1), ['cancel', 'late-retry'])
})

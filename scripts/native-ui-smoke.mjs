// A desktop is required. Only the GPUI side is started. The fixture handles
// every request in memory, including updates, scanning, preferences and exit.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { resolve } from 'node:path'
import { createInterface } from 'node:readline'
import { tutorialSteps } from '../src/tutorial/steps.ts'

const app = process.argv[2]
  ? resolve(process.argv[2])
  : resolve(process.env.CARGO_TARGET_DIR || 'target', 'debug', process.platform === 'win32' ? 'app.exe' : 'app')
const catalog = {
  ui_zoom: 1, region: 'global', repositories: [], repository_sources: [],
  tutorial_watched_steps: tutorialSteps.map(step => step.id),
}
const current = { distribution: 'standalone', update: null, all_failed: false }

async function run(scenario) {
  const child = spawn(app, ['--oc2-gpui-renderer'], { stdio: ['pipe', 'pipe', 'inherit'] })
  const exited = once(child, 'exit')
  const lines = createInterface({ input: child.stdout })
  const sent = new Set()
  const events = []
  let closeTimer
  const send = message => child.stdin.write(JSON.stringify(message) + '\n')
  const timeout = setTimeout(() => child.kill(), 30_000)
  const finishAfter = {
    language: 'get_install_language',
    tutorial: 'get_announcements',
    store: 'refresh_map_sources',
    current: 'native_refresh_sources',
    inventory: 'evaluate_mod_changes',
    blocked: 'check_app_update',
    staging: 'stage_app_update',
    disconnect: 'get_app_distribution',
  }[scenario]
  const offer = {
    current_version: '1.0.0', version: '2.0.0', install_mode: 'deferred', installer_signature: 'fixture',
    installer_url: 'https://example.invalid/fixture', source_channel: 'fixture',
    installer_type: 'fixture', installer_name: 'fixture',
  }
  const mods = scenario === 'inventory'
    ? [{ dll_file: 'Kitchen/Tools.dll', repository_id: 'tools', enabled: true }]
    : []
  const responses = {
    native_preferences: { preferences: scenario === 'language' ? null : { locale: 'en', mode: 'dark' },
      development: false, version: 'fixture' },
    get_install_language: 'en',
    show_system_notification: 'unavailable',
    get_app_distribution: scenario === 'store' ? 'microsoft_store' : 'standalone',
    check_app_update: scenario === 'blocked' ? { ...current, all_failed: true }
      : scenario === 'staging' ? { ...current, update: offer } : current,
    stage_app_update: offer,
    get_dashboard: { config: catalog, game: { game_exists: false } },
    refresh_game_state: { game_exists: false },
    get_preferred_ip_status: { generation: 0, configured: false },
    native_catalog: scenario === 'tutorial' ? { ...catalog, tutorial_watched_steps: [] } : catalog,
    get_local_mods: { generation: 1, mods },
    get_mod_updates: [], rebind_local_mods: mods,
    evaluate_mod_changes: { revision: 'inventory', nodes: [], evaluations: [] },
    native_map_status: {},
    get_diy_level_info: { installed: false },
    get_maps: [], get_level_compression_recoveries: [],
    get_level_sets: scenario === 'inventory' ? [{ dir_name: 'snow', path: 'Maps/snow', enabled: true }] : [],
    get_mod_change_recoveries: [], get_level_compression_progress: null,
    get_announcements: { announcements: [] },
    refresh_user_region: 'global', probe_startup_source: { reachable: true },
    native_refresh_sources: { catalog, targets: [], errors: {} },
    refresh_map_sources: { nodes: [], maps: [] },
    sync_dependency_snapshots: {}, exit_app: null,
  }
  try {
    for await (const line of lines) {
      const { id, command, args } = JSON.parse(line)
      assert.ok(Number.isSafeInteger(id) && !sent.has(id), 'invalid or repeated request id')
      assert.ok(Object.hasOwn(responses, command), 'unexpected request ' + command)
      sent.add(id)
      events.push(command)
      if (scenario === 'disconnect' && command === finishAfter) {
        child.stdin.end()
        continue
      }
      if (command === 'stage_app_update') assert.equal(args.channel, 'fixture')
      if (scenario === 'inventory') {
        if (command === 'get_mod_updates') assert.deepEqual(args.installed, mods)
        if (command === 'evaluate_mod_changes' && responses.get_local_mods.generation === 1) {
          responses.get_local_mods = { generation: 2, mods }
          send({ Event: { name: 'local-mods-changed', value: null } })
          send({ Reply: { id, result: { Ok: responses[command] } } })
          continue
        }
      }
      send({ Reply: { id, result: { Ok: responses[command] } } })
      if (command === finishAfter && !closeTimer) {
        closeTimer = setTimeout(() => send({ Event: { name: 'app-quit-requested', value: null } }), 500)
      }
    }
    const [code] = await exited
    assert.equal(code, 0, 'renderer failed in ' + scenario)
    assert.ok(events.includes(finishAfter), scenario + ' did not reach ' + finishAfter)
    assert.equal(events[0], 'native_preferences')
    if (scenario !== 'disconnect') assert.equal(events.at(-1), 'exit_app')
    if (scenario === 'language') assert.ok(!events.includes('get_app_distribution'))
    if (scenario === 'store') assert.ok(!events.includes('check_app_update'))
    if (['blocked', 'staging'].includes(scenario)) assert.ok(!events.includes('get_dashboard'))
    if (scenario === 'tutorial') assert.ok(!events.includes('probe_startup_source'))
    if (scenario === 'inventory') {
      assert.equal(events.filter(command => command === 'get_local_mods').length, 2)
      for (const command of ['get_diy_level_info', 'get_level_sets', 'evaluate_mod_changes', 'native_map_status']) {
        assert.ok(events.lastIndexOf(command) > events.lastIndexOf('get_local_mods'), command + ' used a stale inventory')
      }
    }
    if (scenario === 'current' || scenario === 'store') {
      for (const command of ['refresh_map_sources', 'native_refresh_sources']) {
        assert.ok(events.indexOf('probe_startup_source') >= 0 && events.indexOf('probe_startup_source') < events.indexOf(command))
      }
    }
    console.log('ok', scenario, events.length, 'requests')
  } finally {
    clearTimeout(timeout)
    clearTimeout(closeTimer)
    if (child.exitCode === null && !child.signalCode) child.kill()
  }
}

for (const scenario of ['language', 'tutorial', 'current', 'inventory', 'store', 'blocked', 'staging', 'disconnect']) {
  await run(scenario)
}

import assert from 'node:assert/strict'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import test from 'node:test'
import { BUILD_KEYS, PLATFORM_KEYS, RELEASE_OWNER, RELEASE_REPO, readProject, updateAssetKey } from '../scripts/release-lib.mjs'
import { buildUpdateKeys, updateFiles } from '../scripts/build-release.mjs'
import { BuildCacheAPI, cacheContext, cacheKeyPrefix, hydrateCache, snapshotCache } from '../scripts/build-cache.mjs'

const source = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8').replace(/\r\n/g, '\n')

test('Cargo config does not require an unprovisioned local compiler wrapper', () => {
  const config = source('src-tauri/.cargo/config.toml')
  const active = config.split('\n').filter(line => !line.trimStart().startsWith('#')).join('\n')
  assert.doesNotMatch(active, /^\s*rustc(?:-workspace)?-wrapper\s*=\s*["'][^"']+["']/m)
})

test('release validation and compiler caching use the desktop workspace', () => {
  const root = process.cwd()
  assert.equal(readProject(root).version, JSON.parse(source('package.json')).version)
  const target = 'x86_64-pc-windows-msvc'
  const { scopes } = cacheContext({ root, target })
  assert.equal(scopes.release, join(root, 'target', target, 'release'))
  assert.equal(scopes.hostRelease, join(root, 'target', 'release'))
  assert.equal(scopes.debug, join(root, 'target', 'debug'))
})

test('proxy fixture explicitly restores blocking socket IO with bounded reads and writes', () => {
  const server = source('src-tauri/src/github_proxy_runtime_tests.rs').split('fn client()')[0]
  assert.match(server, /stream\.set_nonblocking\(false\)/)
  assert.match(server, /set_read_timeout\(Some\(Duration::from_secs\(2\)\)\)/)
  assert.match(server, /set_write_timeout\(Some\(Duration::from_secs\(2\)\)\)/)
  assert.ok(server.indexOf('set_nonblocking(false)') < server.indexOf('stream.read('))
})

test('the release workflow builds Windows x64 and both macOS architectures', () => {
  const targets = ['aarch64-apple-darwin', 'x86_64-apple-darwin', 'x86_64-pc-windows-msvc']
  assert.deepEqual(Object.keys(BUILD_KEYS).sort(), targets)
  assert.deepEqual(PLATFORM_KEYS.slice().sort(), ['windows-x86_64-nsis', 'darwin-aarch64-app', 'darwin-x86_64-app'].sort())
  assert.equal(PLATFORM_KEYS.length, 3)
  const workflow = source('.github/workflows/build.yml')
  const declared = [...workflow.matchAll(/^\s+target: '([^']+)'$/gm)].map(match => match[1]).sort()
  assert.deepEqual(declared, targets)
  const build = workflow.split('\n  build:\n')[1].split('\n  updater-manifest:')[0]
  assert.match(build, /^    timeout-minutes: 120$/m)
  assert.doesNotMatch(workflow, /apt-get|libwebkit2gtk|libappindicator|libfuse/)
  const capabilities = JSON.parse(source('src-tauri/capabilities/default.json'))
  assert.deepEqual(capabilities.platforms.slice().sort(), ['macOS', 'windows'])
  assert.match(workflow, /--bundles \$\{\{ matrix\.target == 'x86_64-pc-windows-msvc' && 'nsis' \|\| 'app,dmg' \}\}/)
  assert.match(build, /node scripts\/build-release\.mjs build --target \$\{\{ matrix\.target \}\} --bundles \$\{\{ matrix\.target == 'x86_64-pc-windows-msvc' && 'nsis' \|\| 'app,dmg' \}\}/)
  assert.match(workflow, /Attach unsigned Microsoft Store MSIX to the release draft/)
  assert.match(workflow, /scripts\/package-msix\.ps1/)
  assert.match(workflow, /scripts\/release\.mjs msix \$env:RELEASE_ID \$package/)
})

test('Intel macOS bundles collect an architecture-specific updater for release 2.6.10', t => {
  const target = 'x86_64-apple-darwin'
  const version = '2.6.10'
  assert.deepEqual(buildUpdateKeys([], target), ['darwin-x86_64-app'])
  assert.deepEqual(buildUpdateKeys(['--bundles', 'app,dmg'], target), ['darwin-x86_64-app'])
  assert.throws(() => buildUpdateKeys(['--bundles', 'dmg'], target), /must include an updater bundle/)
  for (const arch of ['x64', 'x86_64', 'amd64']) {
    assert.equal(updateAssetKey(`OC2ModManager_${arch}.app.tar.gz`, version), 'darwin-x86_64-app')
    assert.equal(updateAssetKey(`OC2ModManager_${version}_${arch}.app.tar.gz`, version), 'darwin-x86_64-app')
  }
  assert.equal(updateAssetKey(`OC2ModManager_${version}_x64.dmg`, version), undefined)
  assert.equal(updateAssetKey('OC2ModManager_2.6.9_x64.app.tar.gz', version), undefined)
  const root = mkdtempSync(join(tmpdir(), 'oc2-intel-updater-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  mkdirSync(join(root, 'macos'))
  writeFileSync(join(root, 'macos/OC2ModManager.app.tar.gz'), 'Intel updater fixture')
  const packages = updateFiles(root, target, version)
  assert.deepEqual([...packages.keys()], ['darwin-x86_64-app'])
  assert.equal(packages.get('darwin-x86_64-app').name, 'OC2ModManager_x64.app.tar.gz')
  assert.throws(() => updateFiles(root, 'aarch64-apple-darwin', version, ['darwin-x86_64-app']), /Unsupported release build target/)
})

test('Linux targets and package formats cannot enter release, cache, or update selection', () => {
  const target = 'x86_64-unknown-linux-gnu'
  assert.throws(() => buildUpdateKeys([], target), /Unsupported release build target/)
  assert.throws(() => updateFiles('unused', target, '2.1.1'), /Unsupported release build target/)
  assert.throws(() => cacheKeyPrefix(target), /Unsupported build-cache target/)
  for (const name of [
    'OC2ModManager_2.1.1_amd64.AppImage',
    'OC2ModManager_2.1.1_amd64.deb',
    'OC2ModManager_2.1.1_x86_64.rpm',
  ]) assert.equal(updateAssetKey(name, '2.1.1'), undefined, name)
})

test('release builds check out the pinned builtin source submodule', () => {
  const modules = source('.gitmodules')
  assert.match(modules, /path = src-tauri\/resources/)
  assert.match(modules, /url = https:\/\/github\.com\/CH3NGYZ\/Overcooked-2-MOD-Manager-Repos\.git/)
  const release = source('.github/workflows/build.yml')
  const build = release.split('\n  build:\n')[1].split('\n  updater-manifest:')[0]
  assert.match(build, /uses: actions\/checkout@v5\s+with:\s+submodules: recursive/)
})

test('only the successful version-tag build publishes its platform cache', () => {
  assert.equal(existsSync(new URL('../.github/workflows/build-cache.yml', import.meta.url)), false)
  const workflow = source('.github/workflows/build.yml')
  assert.match(workflow, /push:\n\s+tags:\n\s+- 'v\*'/)
  const build = workflow.split('\n  build:\n')[1].split('\n  updater-manifest:')[0]
  const steps = build.split('\n      - name: ').slice(1)
  const step = name => {
    const match = steps.find(block => block.startsWith(`${name}\n`))
    assert.ok(match, name)
    return match
  }
  const snapshot = step('Snapshot dependencies from the successful tag build')
  const upload = step('Upload the new platform cache')
  const replace = step('Verify the new platform cache and remove older entries')
  assert.ok(build.indexOf('node scripts/release.mjs msix') < build.indexOf(snapshot))
  assert.ok(build.indexOf(snapshot) < build.indexOf(upload) && build.indexOf(upload) < build.indexOf(replace))
  assert.match(snapshot, /if: github\.event_name == 'push' && steps\.cache\.outputs\.save == 'true'/)
  assert.match(upload, /if: steps\.cache-snapshot\.outcome == 'success'/)
  assert.match(replace, /steps\.cache-upload\.outcome == 'success'/)
  assert.match(replace, /steps\.cache\.outputs\.retry-cleanup == 'true' && steps\.cache-restore\.outcome == 'success'/)
  const download = step('Download the platform cache from its build run')
  assert.match(download, /artifact-ids: \$\{\{ steps\.cache\.outputs\.artifact-id \}\}/)
  assert.match(download, /digest-mismatch: error/)
  assert.match(step('Restore the previous Actions cache during migration'), /steps\.cache-restore\.outcome != 'success'/)
})

const windows = 'x86_64-pc-windows-msvc'
const repo = `${RELEASE_OWNER}/${RELEASE_REPO}`
const workflowPath = '.github/workflows/build.yml'
const digest = `sha256:${'a'.repeat(64)}`
const sha = 'b'.repeat(40)
const cacheArtifact = `oc2-build-v3-${windows}`
const env = {
  GITHUB_ACTIONS: 'true', GITHUB_TOKEN: 'test-token', GITHUB_REPOSITORY: repo, GITHUB_REPOSITORY_ID: '7',
  GITHUB_EVENT_NAME: 'push', GITHUB_REF: 'refs/tags/v2.5.15', GITHUB_REF_NAME: 'v2.5.15', GITHUB_SHA: sha,
  GITHUB_RUN_ID: '20', GITHUB_RUN_NUMBER: '2', GITHUB_WORKFLOW_REF: `${repo}/${workflowPath}@refs/tags/v2.5.15`,
}

function cacheService(artifactRuns, overrides = {}) {
  const routes = new Map()
  const artifacts = artifactRuns.map(([id, runId, runNumber, event = 'push', name = cacheArtifact]) => {
    const workflow_run = { id: runId, repository_id: 7, head_repository_id: 7, head_sha: sha }
    const artifact = { id, name, expired: false, size_in_bytes: 200_000, digest, workflow_run }
    routes.set(`/actions/artifacts/${id}`, artifact)
    routes.set(`/actions/runs/${runId}`, { id: runId, path: workflowPath, event, head_branch: 'v2.5.15', head_sha: sha,
      run_number: runNumber, repository: { id: 7 }, head_repository: { id: 7 } })
    return artifact
  })
  routes.set('/actions/artifacts', { artifacts })
  routes.set(`/compare/${sha}...main`, { merge_base_commit: { sha } })
  routes.set('/actions/caches', { actions_caches: [
    { id: 30, key: `oc2-build-v1-${windows}` }, { id: 31, key: `${cacheKeyPrefix(windows)}abc` },
    { id: 32, key: `${cacheKeyPrefix('aarch64-apple-darwin')}abc` }, { id: 33, key: 'unrelated-cache' },
  ] })
  const deleted = []
  const api = new BuildCacheAPI({ ...env, ...overrides }, async (url, { method }) => {
    const { pathname, searchParams } = new URL(url)
    const path = pathname.slice(`/repos/${repo}`.length)
    if (path === '/actions/artifacts') assert.equal(searchParams.get('name'), cacheArtifact)
    if (method === 'DELETE') { deleted.push(path); return new Response(null, { status: 204 }) }
    assert.ok(routes.has(path), path)
    return Response.json(routes.get(path))
  })
  return { api, deleted, routes }
}

test('cache lookup filters other sources and keeps newer snapshots when retrying an older build', async () => {
  const entries = [[110, 10, 1], [120, 20, 2], [130, 30, 3, 'workflow_dispatch'], [140, 40, 4, 'push', 'other-target']]
  const found = { artifactId: 120, runId: 20, digest }
  const { api } = cacheService(entries)
  assert.deepEqual(await api.plan(windows), { ...found, save: false, retryCleanup: true })
  const old = cacheService(entries, { GITHUB_RUN_ID: '10', GITHUB_RUN_NUMBER: '1' })
  assert.deepEqual(await old.api.plan(windows), { ...found, save: false, retryCleanup: false })
  const fresh = cacheService(entries, { GITHUB_RUN_ID: '50', GITHUB_RUN_NUMBER: '5' })
  assert.deepEqual(await fresh.api.plan(windows), { ...found, save: true, retryCleanup: false })
  fresh.routes.set(`/compare/${sha}...main`, { merge_base_commit: { sha: 'c'.repeat(40) } })
  assert.equal((await fresh.api.plan(windows)).save, false)
  const manual = cacheService(entries, { GITHUB_EVENT_NAME: 'workflow_dispatch' })
  assert.deepEqual(await manual.api.plan(windows), { ...found, save: false, retryCleanup: false })
  await assert.rejects(manual.api.replace(windows, 120, digest), /version tag push/)
  assert.deepEqual(manual.deleted, [])
})

test('cache replacement verifies the new artifact and only deletes older entries for its target', async () => {
  const { api, deleted } = cacheService([[110, 10, 1], [120, 20, 2], [130, 30, 3], [140, 40, 4, 'workflow_dispatch']])
  await assert.rejects(api.replace(windows, 120, `sha256:${'c'.repeat(64)}`), /could not be verified/)
  await assert.rejects(api.replace(windows, 110, digest), /could not be verified/)
  assert.deepEqual(deleted, [])
  await api.replace(windows, 120, digest)
  assert.deepEqual(deleted, ['/actions/artifacts/110', '/actions/caches/30', '/actions/caches/31'])
})

test('cache files exclude the shipped application and only restore compiler output for the same toolchain', t => {
  const root = mkdtempSync(join(tmpdir(), 'oc2-build-cache-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const context = cacheContext({ root, target: windows, cargoHome: join(root, 'cargo'), npmCache: join(root, 'npm'), rustc: 'matching' })
  const put = (scope, path) => {
    const file = join(context.scopes[scope], path)
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, path)
  }
  put('npm', 'content-v2/download')
  put('crates', 'registry/dependency.crate')
  put('release', 'deps/libdependency-123.rlib')
  put('release', '.fingerprint/dependency-123/lib-dependency')
  put('release', 'build/app-123/out/github_app.rs')
  put('release', 'deps/libapp_lib-123.rlib')
  put('release', 'deps/liboc2_native-123.rlib')
  put('hostRelease', 'build/oc2-native-123/out/messages.json')
  put('debug', '.fingerprint/oc2-native-123/lib-oc2_native')
  put('release', 'deps/OC2ModManager.exe')
  put('release', 'bundle/nsis/manager.exe')
  const manifest = snapshotCache(context)
  assert.deepEqual(manifest.entries.map(({ path }) => path).sort(), [
    '.fingerprint/dependency-123/lib-dependency', 'content-v2/download', 'deps/libdependency-123.rlib', 'registry/dependency.crate',
  ])
  for (const scope of ['npm', 'crates', 'release']) rmSync(context.scopes[scope], { recursive: true })
  assert.equal(hydrateCache({ ...context, rustc: 'different' }), 2)
  assert.equal(existsSync(context.scopes.release), false)
  assert.equal(hydrateCache(context), 4)
  assert.equal(readFileSync(join(context.scopes.release, 'deps/libdependency-123.rlib'), 'utf8'), 'deps/libdependency-123.rlib')
})

test('legacy caches validate the whole snapshot but restore only current dependencies', t => {
  const root = mkdtempSync(join(tmpdir(), 'oc2-legacy-cache-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const context = cacheContext({ root, target: 'aarch64-apple-darwin', rustc: 'matching',
    cargoHome: join(root, 'cargo'), npmCache: join(root, 'npm') })
  const legacy = { ...context, cache: join(root, 'src-tauri/target/ci-build-cache') }
  // v2.5.15 snapshot with four one-byte files. The budget includes both application outputs.
  const entries = [
    ['crates', 'registry/dependency.crate'],
    ['release', 'deps/OC2ModManager-123.d'],
    ['debug', 'deps/libdependency-123.rlib'],
    ['debug', 'build/app/hash/out/acl-manifests.json'],
  ].map(([scope, path]) => ({ scope, path, size: 1, mode: 0o644, mtime: 1700000000000 }))
  const manifest = { format: 1, target: context.target, rustc: context.rustc, budgetBytes: 82376, entries }
  for (const { scope, path } of entries) {
    const file = join(legacy.cache, scope, path)
    mkdirSync(dirname(file), { recursive: true })
    writeFileSync(file, 'x')
  }
  const save = () => writeFileSync(join(legacy.cache, 'manifest.json'), JSON.stringify(manifest))
  save()
  assert.equal(hydrateCache({ ...legacy, rustc: 'different' }), 1)
  assert.equal(existsSync(context.scopes.debug), false)
  assert.equal(hydrateCache(legacy), 2)
  assert.equal(readFileSync(join(context.scopes.crates, 'registry/dependency.crate'), 'utf8'), 'x')
  assert.equal(readFileSync(join(context.scopes.debug, 'deps/libdependency-123.rlib'), 'utf8'), 'x')
  assert.equal(existsSync(join(context.scopes.debug, 'build/app')), false)
  assert.equal(existsSync(context.scopes.release), false)

  manifest.budgetBytes--
  save()
  assert.throws(() => hydrateCache(legacy), /budget does not match/)
  manifest.budgetBytes++
  save()
  renameSync(legacy.cache, context.cache)
  assert.throws(() => hydrateCache(context), /Invalid cache manifest entry/)
})

test('direct Cargo builds reject unsupported operating systems before generating app resources', () => {
  const build = source('src-tauri/build.rs')
  assert.match(build, /matches!\(target_os\.as_str\(\), "windows" \| "macos"\)/)
  assert.ok(build.indexOf('matches!(target_os.as_str()') < build.indexOf('embed_repository_sources();'))
})

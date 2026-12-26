import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { appendFileSync, chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import { BUILD_KEYS, RELEASE_OWNER, RELEASE_REPO } from './release-lib.mjs'

export const MAX_CACHE_BYTES = 1800 * 1024 * 1024
export const CACHE_DIRECTORY = 'target/ci-build-cache-artifact'
// Existing Actions caches restore into the pre-workspace directory.
const legacyDirectory = 'src-tauri/target/ci-build-cache'
const manifestReserve = 64 * 1024
const prefix = 'oc2-build-v2-'
const legacyFixedPrefix = 'oc2-build-v1-'
const repository = `${RELEASE_OWNER}/${RELEASE_REPO}`
const workflow = '.github/workflows/build.yml'

// Only the migration fallback uses the lockfile-based Actions cache key.
function dependencyHash(root) {
  const hash = createHash('sha256')
  for (const file of ['package-lock.json', 'Cargo.lock']) {
    hash.update(readFileSync(join(root, file)))
  }
  return hash.digest('hex').slice(0, 12)
}

function cacheKey(target) {
  return `${cacheKeyPrefix(target)}${dependencyHash(process.cwd())}`
}

export function cacheKeyPrefix(target) {
  if (!Object.hasOwn(BUILD_KEYS, target)) throw new Error('Unsupported build-cache target')
  return `${prefix}${target}-`
}

function artifactName(target) {
  cacheKeyPrefix(target)
  return `oc2-build-v3-${target}`
}

function below(base, path) {
  const suffix = relative(base, path)
  if (!suffix || isAbsolute(suffix) || suffix === '..' || suffix.startsWith(`..${sep}`)) {
    throw new Error('Cache path escapes its allowed directory')
  }
  return path
}

function noLinks(base, path) {
  let current = resolve(path)
  if (current !== base) below(base, current)
  while (true) {
    if (lstatSync(current, { throwIfNoEntry: false })?.isSymbolicLink()) throw new Error('Cache paths must not contain links')
    if (current === base) break
    current = dirname(current)
  }
}

function entryPath(base, path) {
  if (typeof path !== 'string' || path.length > 1024 || /[\\:\x00-\x1f]/.test(path)
    || path.split('/').some(part => !part || part === '.' || part === '..')) {
    throw new Error('Invalid cache entry path')
  }
  const result = below(base, resolve(base, ...path.split('/')))
  noLinks(base, result)
  return result
}

export function cacheContext({ root = process.cwd(), target, cargoHome = process.env.CARGO_HOME || join(homedir(), '.cargo'),
  npmCache = process.env.NPM_CONFIG_CACHE || join(process.env.RUNNER_TEMP || join(root, 'target'), 'oc2-npm-cache'), rustc } = {}) {
  cacheKeyPrefix(target)
  root = resolve(root)
  const targetRoot = join(root, 'target')
  const cache = join(root, CACHE_DIRECTORY)
  noLinks(root, cache)
  return {
    root, target, cache, rustc,
    scopes: {
      npm: join(resolve(npmCache), '_cacache'),
      crates: join(resolve(cargoHome), 'registry/cache'),
      index: join(resolve(cargoHome), 'registry/index'),
      sources: join(resolve(cargoHome), 'registry/src'),
      release: join(targetRoot, target, 'release'),
      hostRelease: join(targetRoot, 'release'),
      debug: join(targetRoot, 'debug'),
    },
    npmCache: resolve(npmCache),
  }
}

function accepted(scope, path, legacy = false) {
  if (typeof path !== 'string') return false
  if (['npm', 'crates', 'index', 'sources'].includes(scope)) return true
  const [directory, name] = path.split('/')
  // Old Actions caches could include build/app and binaries named after the product.
  const appOutput = legacy ? /^(lib)?app[-_.]/ : /^(?:lib)?(?:app|OC2ModManager|oc2[-_]native)(?:$|[-_.])/i
  return ['deps', 'build', '.fingerprint'].includes(directory) && name
    && !appOutput.test(name) && !path.endsWith('.lock')
}

function filesIn(base, scope, path = '') {
  const directory = path ? join(base, path) : base
  if (!existsSync(directory)) return []
  if (lstatSync(directory).isSymbolicLink()) return []
  const files = []
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const child = path ? `${path}/${entry.name}` : entry.name
    if (!path && !['npm', 'crates', 'index', 'sources'].includes(scope) && !['deps', 'build', '.fingerprint'].includes(entry.name)) continue
    if (entry.isDirectory()) files.push(...filesIn(base, scope, child))
    else if (entry.isFile()) {
      const stat = lstatSync(join(base, child))
      files.push({ path: child, size: stat.size, mtime: stat.mtimeMs, mode: stat.mode & 0o777 })
    }
  }
  return files
}

// The byte budget includes per-file tar/manifest overhead, not only payload bytes.
function entryBytes(entry) { return entry.size + 4096 + Buffer.byteLength(entry.path) * 4 }

function removeSnapshot(context) {
  noLinks(context.root, context.cache)
  below(context.root, context.cache)
  rmSync(context.cache, { recursive: true, force: true })
}

export function snapshotCache(context, maxBytes = MAX_CACHE_BYTES) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < manifestReserve || maxBytes > MAX_CACHE_BYTES) throw new Error('Invalid cache budget')
  removeSnapshot(context)
  mkdirSync(context.cache, { recursive: true })
  const entries = []
  let bytes = manifestReserve
  let skipped = 0
  for (const [scope, base] of Object.entries(context.scopes)) {
    noLinks(base, base)
    const files = filesIn(base, scope).filter(entry => accepted(scope, entry.path))
      .sort((a, b) => b.mtime - a.mtime || a.path.localeCompare(b.path))
    for (const entry of files) {
      const cost = entryBytes(entry)
      if (bytes + cost > maxBytes) { skipped++; continue }
      const source = entryPath(base, entry.path)
      const destination = entryPath(join(context.cache, scope), entry.path)
      mkdirSync(dirname(destination), { recursive: true })
      copyFileSync(source, destination)
      chmodSync(destination, entry.mode)
      entries.push({ scope, path: entry.path, size: entry.size, mode: entry.mode, mtime: entry.mtime })
      bytes += cost
    }
  }
  if (!entries.length) throw new Error('Refusing to replace a cache with an empty snapshot')
  const manifest = { format: 1, target: context.target, rustc: context.rustc, entries, budgetBytes: bytes }
  writeFileSync(join(context.cache, 'manifest.json'), JSON.stringify(manifest))
  console.log(`Build cache snapshot: ${entries.length} files, budget ${bytes}/${maxBytes} bytes, ${skipped} files omitted`)
  return manifest
}

function checkedManifest(context, legacy) {
  const file = join(context.cache, 'manifest.json')
  noLinks(context.root, file)
  if (!existsSync(file)) return undefined
  if (lstatSync(file).size > 32 * 1024 * 1024) throw new Error('Cache manifest is too large')
  const manifest = JSON.parse(readFileSync(file, 'utf8'))
  if (manifest.format !== 1 || manifest.target !== context.target || !Array.isArray(manifest.entries) || !manifest.entries.length) {
    throw new Error('Cache snapshot identity does not match')
  }
  let bytes = manifestReserve
  const seen = new Set()
  for (const entry of manifest.entries) {
    const identity = `${entry.scope}/${entry.path}`
    if (!Object.hasOwn(context.scopes, entry.scope) || !accepted(entry.scope, entry.path, legacy)
      || !Number.isSafeInteger(entry.size) || entry.size < 0 || !Number.isFinite(entry.mtime)
      || !Number.isInteger(entry.mode) || entry.mode < 0 || entry.mode > 0o777
      || seen.has(identity)) throw new Error('Invalid cache manifest entry')
    seen.add(identity)
    const source = entryPath(join(context.cache, entry.scope), entry.path)
    const stat = lstatSync(source)
    if (!stat.isFile() || stat.size !== entry.size) throw new Error('Cache snapshot file is missing or incomplete')
    entryPath(context.scopes[entry.scope], entry.path)
    bytes += entryBytes(entry)
    if (bytes > MAX_CACHE_BYTES) throw new Error('Cache snapshot exceeds its byte budget')
  }
  if (manifest.budgetBytes !== bytes) throw new Error('Cache snapshot budget does not match')
  return manifest
}

export function hydrateCache(context) {
  const legacy = context.cache === join(context.root, legacyDirectory)
  const manifest = checkedManifest(context, legacy)
  if (!manifest) { console.log('No shared build cache; proceeding with a cold build'); return 0 }
  let restored = 0
  for (const entry of manifest.entries) {
    // Validate and budget the original snapshot in full, then apply today's restore policy.
    if (legacy && !accepted(entry.scope, entry.path)) continue
    if (!['npm', 'crates', 'index', 'sources'].includes(entry.scope) && manifest.rustc !== context.rustc) continue
    const source = entryPath(join(context.cache, entry.scope), entry.path)
    const destination = entryPath(context.scopes[entry.scope], entry.path)
    mkdirSync(dirname(destination), { recursive: true })
    copyFileSync(source, destination)
    chmodSync(destination, entry.mode)
    utimesSync(destination, new Date(entry.mtime), new Date(entry.mtime))
    restored++
  }
  console.log(`Restored ${restored} shared cache files; Rust toolchain ${manifest.rustc === context.rustc ? 'matches' : 'changed, compiled objects skipped'}`)
  return restored
}

function legacyNodePrefix(target) {
  if (target.endsWith('windows-msvc')) return 'node-cache-Windows-x64-npm-'
  return `node-cache-macOS-${target.startsWith('aarch64') ? 'arm64' : 'x64'}-npm-`
}

export function managedCache(key, target) {
  const targetPrefix = cacheKeyPrefix(target)
  return typeof key === 'string' && (
    key.startsWith(targetPrefix)
    || key === `${legacyFixedPrefix}${target}`
    || key.startsWith(legacyNodePrefix(target))
    || new RegExp(`^v[0-9]+-rust-${target}-build-`).test(key)
  )
}

const positiveInteger = value => Number.isSafeInteger(value) && value > 0
const versionTag = value => /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(value)
const commitSha = value => /^[a-f0-9]{40}$/.test(value)
const sha256Digest = value => /^sha256:[a-f0-9]{64}$/.test(value)

function tagPush(env) {
  const id = Number(env.GITHUB_RUN_ID)
  const number = Number(env.GITHUB_RUN_NUMBER)
  if (env.GITHUB_ACTIONS !== 'true' || env.GITHUB_REPOSITORY !== repository || env.GITHUB_EVENT_NAME !== 'push'
    || env.GITHUB_REF !== `refs/tags/${env.GITHUB_REF_NAME}` || !versionTag(env.GITHUB_REF_NAME)
    || env.GITHUB_WORKFLOW_REF !== `${repository}/${workflow}@${env.GITHUB_REF}`
    || !positiveInteger(id) || !positiveInteger(number) || !commitSha(env.GITHUB_SHA)) return undefined
  return { id, number, sha: env.GITHUB_SHA }
}

export class BuildCacheAPI {
  constructor(env = process.env, fetcher = fetch) {
    this.repositoryId = Number(env.GITHUB_REPOSITORY_ID)
    if (env.GITHUB_REPOSITORY !== repository || !positiveInteger(this.repositoryId) || !env.GITHUB_TOKEN?.trim()) {
      throw new Error('Shared build caches require the release repository and its Actions token')
    }
    this.source = tagPush(env)
    this.token = env.GITHUB_TOKEN
    this.fetcher = fetcher
  }

  async request(path, method = 'GET') {
    const response = await this.fetcher(`https://api.github.com/repos/${repository}${path}`, {
      method,
      headers: { Authorization: `Bearer ${this.token}`, Accept: 'application/vnd.github+json',
        'X-GitHub-Api-Version': '2022-11-28', 'User-Agent': 'OC2ModHub-build-cache' },
      signal: AbortSignal.timeout(30_000),
    })
    if (method === 'DELETE' && response.status === 404) return undefined
    if (!response.ok) throw new Error(`Build cache ${method} failed (HTTP ${response.status})`)
    return response.status === 204 ? undefined : response.json()
  }

  async list(path, field, query = {}) {
    const entries = []
    for (let page = 1; page <= 100; page++) {
      const params = new URLSearchParams({ per_page: 100, page, ...query })
      const result = (await this.request(`${path}?${params}`))[field]
      if (!Array.isArray(result) || result.length > 100) throw new Error('Invalid cache list response')
      entries.push(...result)
      if (result.length < 100) return entries
    }
    throw new Error('Too many cache pages; no caches were deleted')
  }

  async onMain(sha) {
    const comparison = await this.request(`/compare/${sha}...main?per_page=1`)
    return comparison.merge_base_commit?.sha === sha
  }

  async snapshot(artifact, name) {
    const source = artifact?.workflow_run
    if (artifact?.name !== name || artifact.expired !== false || !positiveInteger(artifact.id)
      || !positiveInteger(artifact.size_in_bytes) || artifact.size_in_bytes > MAX_CACHE_BYTES
      || !sha256Digest(artifact.digest) || !positiveInteger(source?.id)
      || source.repository_id !== this.repositoryId || source.head_repository_id !== this.repositoryId
      || !commitSha(source.head_sha)) return undefined
    const run = await this.request(`/actions/runs/${source.id}`)
    if (run.id !== source.id || run.path !== workflow || run.event !== 'push'
      || run.repository?.id !== this.repositoryId || run.head_repository?.id !== this.repositoryId
      || !versionTag(run.head_branch) || run.head_sha !== source.head_sha
      || !positiveInteger(run.run_number)) return undefined
    if (!await this.onMain(run.head_sha)) return undefined
    return { id: artifact.id, digest: artifact.digest, runId: run.id, number: run.run_number, sha: run.head_sha }
  }

  async snapshots(target) {
    const name = artifactName(target)
    const artifacts = await this.list('/actions/artifacts', 'artifacts', { name })
    const snapshots = []
    for (const artifact of artifacts) {
      const snapshot = await this.snapshot(artifact, name)
      if (snapshot) snapshots.push(snapshot)
    }
    // run_number is unchanged on retries; a late retry must not replace a newer run.
    return snapshots.sort((a, b) => b.number - a.number)
  }

  async plan(target) {
    const [latest] = await this.snapshots(target)
    const source = this.source
    const save = Boolean(source && (!latest || latest.number < source.number) && await this.onMain(source.sha))
    const retryCleanup = Boolean(source && latest?.runId === source.id && latest.sha === source.sha)
    return { runId: latest?.runId, artifactId: latest?.id, digest: latest?.digest, save, retryCleanup }
  }

  async replace(target, id, digest) {
    const source = this.source
    if (!source || !positiveInteger(id) || !sha256Digest(digest)) throw new Error('A version tag push and new artifact are required to replace a cache')
    const current = await this.snapshot(await this.request(`/actions/artifacts/${id}`), artifactName(target))
    if (current?.id !== id || current.digest !== digest || current.runId !== source.id
      || current.number !== source.number || current.sha !== source.sha) {
      throw new Error('New cache artifact could not be verified; previous caches were retained')
    }
    const older = (await this.snapshots(target)).filter(entry => entry.number < current.number)
    const legacy = (await this.list('/actions/caches', 'actions_caches')).filter(entry => managedCache(entry.key, target))
    if (legacy.some(entry => !positiveInteger(entry.id))) throw new Error('Invalid legacy cache ID; no caches were deleted')
    for (const entry of older) await this.request(`/actions/artifacts/${entry.id}`, 'DELETE')
    for (const entry of legacy) await this.request(`/actions/caches/${entry.id}`, 'DELETE')
    console.log(`Verified ${target} snapshot ${id}; removed ${older.length} older artifacts and ${legacy.length} legacy caches`)
  }
}

async function main() {
  const [command, target, restoreFrom] = process.argv.slice(2)
  const context = cacheContext({ target })
  if (command === 'init') {
    const output = process.env.GITHUB_OUTPUT
    appendFileSync(output, `key=${cacheKey(target)}\nrestore-key=${cacheKeyPrefix(target)}\nlegacy-path=${legacyDirectory}\npath=${CACHE_DIRECTORY}\nname=${artifactName(target)}\n`)
    appendFileSync(process.env.GITHUB_ENV, `NPM_CONFIG_CACHE=${context.npmCache}\n`)
    const { runId, artifactId, digest, save, retryCleanup } = await new BuildCacheAPI().plan(target)
    appendFileSync(output, `run-id=${runId ?? ''}\nartifact-id=${artifactId ?? ''}\nartifact-digest=${digest ?? ''}\nsave=${save}\nretry-cleanup=${retryCleanup}\n`)
    return
  }
  if (command === 'replace') {
    const { CACHE_ARTIFACT_ID, CACHE_ARTIFACT_DIGEST } = process.env
    const digest = CACHE_ARTIFACT_DIGEST?.startsWith('sha256:') ? CACHE_ARTIFACT_DIGEST : `sha256:${CACHE_ARTIFACT_DIGEST}`
    await new BuildCacheAPI().replace(target, Number(CACHE_ARTIFACT_ID), digest)
    return
  }
  const compiler = spawnSync('rustc', ['--version', '--verbose'], { encoding: 'utf8', windowsHide: true })
  if (compiler.status !== 0) throw new Error('Cannot identify the build-cache Rust toolchain')
  context.rustc = compiler.stdout.trim()
  if (command === 'restore') {
    const legacy = { ...context, cache: join(context.root, legacyDirectory) }
    if (restoreFrom !== 'artifact' && restoreFrom !== 'legacy') throw new Error('Unknown cache restore source')
    const snapshot = restoreFrom === 'artifact' ? context : legacy
    try {
      if (restoreFrom === 'artifact' && !existsSync(join(snapshot.cache, 'manifest.json'))) throw new Error('Downloaded cache is missing its manifest')
      hydrateCache(snapshot)
    } finally {
      // Do not let node --test discover third-party tests in the staging snapshot.
      removeSnapshot(context)
      if (restoreFrom === 'legacy') removeSnapshot(legacy)
    }
  } else if (command === 'snapshot') {
    snapshotCache(context)
  } else throw new Error('Unknown build-cache command')
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch(error => { console.error(error.message); process.exitCode = 1 })
}

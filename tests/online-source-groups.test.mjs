import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { registerHooks, stripTypeScriptTypes } from 'node:module'
import test from 'node:test'
import { parse } from '@vue/compiler-sfc'
import ts from 'typescript'
import { computed, effectScope, nextTick, ref, shallowRef } from 'vue'
import { onlineMapGroups, onlineModGroups, selectedSource } from '../src/onlineSourceGroups.ts'
import { matchesOnlineMap } from '../src/mapSearch.ts'
import { markdownSummary } from '../src/markdown.ts'
import { packageReleaseBody } from '../src/packageReleaseNotes.ts'
import { mapCardAction, mapCardActionLabel, mapCardStatus, mapCardSwitchTarget } from '../src/mapCardStatus.ts'
import { cachedInstallRelease } from '../src/repositoryAssets.ts'
import { mapCatalogSelectionReady } from '../src/mapVersion.ts'
import { createRefreshState } from '../src/refreshState.ts'
import { useListVisibility } from '../src/composables/useListVisibility.ts'
import { onlineModRelease, sortOnlineModsByTime } from '../src/onlineReleaseTime.ts'
import { modRepositoryIsAvailable } from '../src/repositoryAvailability.ts'
import { repositoryInstallAction, repositoryStatus } from '../src/statusTags.ts'
import { useSourceGroupTree } from '../src/composables/useSourceGroupTree.ts'

registerHooks({
  resolve(specifier, context, next) {
    if (specifier.startsWith('.') && !specifier.endsWith('.ts')) return next(`${specifier}.ts`, context)
    return next(specifier, context)
  },
  load(url, context, next) {
    if (url.endsWith('/src/i18n.ts')) return { format: 'module', shortCircuit: true, source: 'export const t = key => key' }
    return next(url, context)
  },
})
const { useOnlineSourceCards } = await import('../src/composables/useOnlineSourceCards.ts')

const release = (tag, date) => ({ tag_name: tag, version: tag, tag_created_at: date, assets: [] })
const repo = (id, props = {}) => ({
  id, name: id, source_id: 'official', repository_group: 'web', plugin_guid: 'oc2.web',
  bundled_plugin_guids: ['oc2.extension'], enabled: true, region: 'cn', platform: 'windows',
  provider: 'gitcode', username: 'owner', repository: id, channel: 'stable', download_mode: 'release',
  install_target: 'plugins', asset_rules: [], cached_releases: [release('v2.0', '2026-01-01')], ...props,
})
const mirror = (props = {}) => repo('global', { region: 'global', provider: 'github',
  cached_releases: [release('v1.0', '2026-12-01')], ...props })
const configFor = (repositories, sources = [{ id: 'official' }]) => ({
  region: 'cn', platform: 'windows', repositories, repository_sources: sources,
})
const modGroups = (config, installed = []) => onlineModGroups(config.repositories.filter(item =>
  modRepositoryIsAvailable(item, config.repository_sources, config.region, config.platform)), config, installed)
const map = (id, props = {}) => ({
  id, source_id: id, enabled: true, name: id, provider: 'gitee', username: 'author', repository: id,
  author: 'Author', level_set_name: 'Map', level_set_name_zh: '地图', latest_tag: 'r1', cached_releases: [], ...props,
})
const local = { author: 'Author', name: 'Map', name_zh: '地图', installed_repository_id: 'foreign', enabled: false }
const ids = list => list.map(item => item.id)
const members = groups => groups.map(group => ids(group.members))

test('explicit mirrors need the same source, nonempty group, primary GUID, channel, members, mode and target', () => {
  const current = repo('cn')
  assert.deepEqual(members(modGroups(configFor([mirror({ plugin_guid: ' OC2.Web ' }), current]))), [['cn', 'global']])
  for (const invalid of [{ source_id: 'other' }, { repository_group: 'other' }, { repository_group: '  ' },
    { plugin_guid: '' }, { plugin_guid: 'oc2.different' }, { bundled_plugin_guids: [] }, { channel: 'beta' },
    { install_target: 'other' }, { download_mode: 'repository_file' }, { platform: 'macos' }, { enabled: false }]) {
    const config = configFor([current, mirror(invalid)], [{ id: 'official' }, { id: 'other' }])
    assert.deepEqual(members(modGroups(config)), [['cn']], JSON.stringify(invalid))
  }
  for (const fields of [{ repository_group: undefined }, { repository_group: '' }, { plugin_guid: '' }, { source_id: undefined }]) {
    assert.deepEqual(members(modGroups(configFor([repo('one', fields), repo('two', fields)]))), [['one'], ['two']])
  }
  assert.deepEqual(members(modGroups(configFor([current, repo('two')]))), [['cn', 'two']])
})

test('no cross-region back door through missing, duplicate or region-restricted declarations', () => {
  const current = repo('cn'), foreign = mirror()
  assert.deepEqual(modGroups(configFor([foreign])), [])
  assert.deepEqual(onlineModGroups([], configFor([current, foreign]), []), [])
  assert.deepEqual(members(modGroups(configFor([current, foreign, foreign]))), [['cn']])
  for (const sources of [[{ id: 'official' }, { id: 'official' }], [{ id: 'official', region: 'cn' }],
    [{ id: 'official', parent_id: 'root' }, { id: 'root', region: 'cn' }]]) {
    assert.deepEqual(members(modGroups(configFor([current, foreign], sources))), [['cn']])
  }
})

test('one-way MOD mirrors offer GitCode, Gitee, GitHub in mainland China and only GitHub internationally', () => {
  const gitcode = repo('gitcode', { cross_region_for: 'cn' })
  const gitee = repo('gitee', { provider: 'gitee', cross_region_for: 'cn' })
  for (const region of ['global', undefined]) {
    const github = mirror({ region, cross_region_for: 'cn' })
    const config = configFor([gitcode, gitee, github])
    const [mainland] = modGroups(config)
    assert.deepEqual(ids(mainland.members), ['gitcode', 'gitee', 'global'])
    assert.equal(selectedSource(mainland), gitcode)
    assert.equal(selectedSource(mainland, github.id), github)
    const [international] = modGroups({ ...config, region: 'global' }, [{ repository_id: gitee.id }])
    assert.deepEqual(ids(international.members), ['global'])
    assert.equal(selectedSource(international, gitee.id), github)
  }
})

test('binding wins over replacement/possible IDs; grouped time uses all members, not the selected release', () => {
  const current = repo('cn'), foreign = mirror(), other = repo('middle', { repository_group: 'other',
    cached_releases: [release('v12', '2026-06-01')] })
  const config = configFor([other, current, foreign])
  const mod = { repository_id: 'cn', repository_ids: ['cn', 'global'], replacement_repository_id: 'cn',
    repository_binding: { provider: 'github', owner: 'Owner', repository: 'GLOBAL', channel: 'stable', tag: 'v1.0' } }
  const groups = modGroups(config, [mod])
  const group = groups[1]
  assert.deepEqual(ids(group.installed), ['global'])
  assert.equal(selectedSource(group), current)
  assert.equal(selectedSource(group, foreign.id), foreign)
  assert.equal(selectedSource(group, 'stale'), current)
  assert.equal(selectedSource(modGroups(config, [{ repository_ids: ['global'] }])[1]), current)
  for (const item of [current, foreign]) {
    const rows = sortOnlineModsByTime([other, item], target => groups.find(g => g.members.includes(target)))
    assert.deepEqual(ids(rows.map(row => row.repo)), [item.id, 'middle'])
    assert.equal(rows[0].time.timestamp, Date.parse('2026-12-01'))
    assert.equal(onlineModRelease(rows[0].repo).tag_name, item === current ? 'v2.0' : 'v1.0')
  }
})

test('a GitHub installation does not override a newer Gitee release or the same-version provider preference', () => {
  const gitcode = repo('gitcode')
  const github = mirror({ cached_releases: [release('v2.0', '2026-01-01')] })
  for (const [tag, expected] of [['v2.1-beta.1', 'gitee'], ['v2.0-fix.1', 'gitcode'], ['v2.0', 'gitcode']]) {
    const gitee = repo('gitee', { provider: 'gitee', cached_releases: [release(tag, '2026-01-01')] })
    const installed = [{ repository_id: github.id }]
    const [both] = modGroups(configFor([gitee, github, gitcode]), installed)
    const [withoutGitCode] = modGroups(configFor([github, gitee]), installed)
    assert.equal(selectedSource(both).id, expected)
    assert.equal(selectedSource(withoutGitCode), tag === 'v2.0-fix.1' ? github : gitee)
    assert.deepEqual(both.installed, [github])
    assert.equal(selectedSource(both, github.id), github)
  }
})

test('map sources sort by version and prefer the author over the same-platform community discovery', () => {
  const github = map('foreign', { provider: 'github', latest_tag: 'v1.2.3-fix.1', region_alternative: true })
  const community = map('discovered', { source_id: 'gitee-map-community', latest_tag: 'v1.2.4-beta.1' })
  const staticCommunity = map('static-community', { provider: 'github', source_id: 'community-maps', latest_tag: 'v1.2.4-beta.1' })
  const author = map('author', { provider: 'github', latest_tag: '1.2.4-beta1' })
  const gitcode = map('gitcode', { provider: 'gitcode', latest_tag: 'v1.2.3-fix.1' })
  const unknown = map('unknown', { latest_tag: 'nightly' })
  const declaredVersion = map('declared', { latest_tag: 'release-42', asset_versions: [{ mapset_version: '1.2.5', info_version: '3.0' }] })
  const [group] = onlineMapGroups([unknown, community, staticCommunity, github, gitcode, author, declaredVersion], [local])
  assert.deepEqual(ids(group.members), ['declared', 'discovered', 'author', 'static-community', 'gitcode', 'foreign', 'unknown'])
  assert.equal(selectedSource(group), declaredVersion)
  assert.equal(selectedSource(group, author.id), author)
  assert.equal(selectedSource(group, github.id), github)
  assert.deepEqual(group.installed, [github])
  assert.equal(group.anchor, unknown)
})

test('mapid is ASCII-insensitive; conflicting identities and ambiguous triples never bridge distinct mapids', () => {
  const a = map('a', { mapid: 'First' }), b = map('b', { mapid: ' first ', level_set_name_zh: '' })
  const c = map('c', { mapid: 'Second' }), legacy = map('legacy', { author: ' author ' })
  assert.deepEqual(members(onlineMapGroups([a, b, legacy], [])), [['a', 'b', 'legacy']])
  assert.deepEqual(members(onlineMapGroups([a, c, legacy, b], [])), [['a', 'b'], ['c'], ['legacy']])
  assert.deepEqual(members(onlineMapGroups([legacy, c, b, a], [])), [['legacy'], ['c'], ['b', 'a']])
  for (const conflict of [{ author: 'other' }, { level_set_name: 'other' }, { level_set_name_zh: '别名' }]) {
    assert.deepEqual(members(onlineMapGroups([a, b, map('bad', { mapid: 'First', ...conflict })], [])), [['a'], ['b'], ['bad']])
  }
  for (const missing of ['level_set_name_zh', 'author', 'level_set_name']) {
    const rows = ['a', 'b'].map(id => map(id, { [missing]: ' ' }))
    assert.deepEqual(members(onlineMapGroups(rows, [])), [['a'], ['b']])
  }
  assert.deepEqual(members(onlineMapGroups([legacy, map('old')], [])), [['legacy', 'old']])
})

test('falls back to the current-region map when versions cannot be compared, without rebinding the installed source', () => {
  const other = map('foreign', { region_alternative: true, latest_package_uploaded_at: 100 })
  const here = map('here', { latest_package_uploaded_at: 200 })
  const rows = [other, here, map('disabled', { enabled: false })]
  const [group] = onlineMapGroups(rows, [local])
  assert.deepEqual(ids(group.members), ['foreign', 'here'])
  assert.equal(selectedSource(group), here)
  assert.equal(selectedSource(onlineMapGroups(rows, [])[0]), here)
  assert.equal(selectedSource(group, 'foreign'), other)
  assert.equal(group.time.timestamp, 200)
  assert.equal(mapCardActionLabel(here, [local], rows), 'mapVersion.switchSource')
  assert.equal(mapCardSwitchTarget(here, [local]), local)
  assert.equal(local.installed_repository_id, 'foreign')
  assert.deepEqual(onlineMapGroups([other], [local]), [])
})

test('searches any member once, resolves late focus in collapsed directories and preserves manual selection across refresh', async t => {
  const scope = effectScope()
  t.after(() => scope.stop())
  const catalog = shallowRef([]), focus = ref('foreign'), query = ref('')
  const [cards, tree] = scope.run(() => {
    const groups = computed(() => onlineMapGroups(catalog.value, []))
    const cards = useOnlineSourceCards(groups, item => matchesOnlineMap(item, query.value, item.name), item => item.name, item => item.latest_tag)
    const tree = useSourceGroupTree(() => cards.visible.value.map(item => ({ item, sourceId: 'child', sourceLabel: 'Child', group: 'A', groupLabel: 'A' })),
      () => ({ order: [{ id: 'root', label: 'Root' }, { id: 'child', parentId: 'root', label: 'Child' }], ungrouped: { id: 'none', label: 'None' } }), () => false)
    tree.setOpenSources([]); tree.setOpenGroups([])
    cards.followFocus(focus, item => tree.revealItem(row => row.id === item.id))
    return [cards, tree]
  })
  const current = map('here'), foreign = map('foreign', { region_alternative: true, provider: 'github', latest_tag: 'v14', level_names: [{ name: 'Needle' }] })
  catalog.value = [current, foreign]
  await nextTick()
  assert.deepEqual(ids(cards.visible.value), ['foreign'])
  assert.deepEqual(tree.sourcesExpanded.value.sort(), ['child', 'root'])
  assert.deepEqual(tree.groupsExpanded.value, ['child::group:a'])
  cards.selectSource('here')
  query.value = 'needle'
  assert.deepEqual(ids(cards.visible.value), ['here'])
  const choice = cards.sourceChoice(current)
  assert.equal(choice.options.length, 2)
  assert.match(choice.options[0].label, /GitHub.*v14.*foreign/)
  assert.match(choice.options[1].label, /Gitee.*r1.*here/)
  catalog.value = [current, { ...foreign, latest_tag: 'v15' }]
  await nextTick()
  assert.equal(cards.visible.value[0], current)
  assert.match(cards.sourceChoice(current).options[0].label, /v15/)
  query.value = 'no match'
  assert.deepEqual(cards.visible.value, [])
  query.value = ''
  cards.selectSource('foreign')
  catalog.value = [current]
  assert.equal(cards.visible.value[0], current)
  assert.equal(cards.sourceChoice(current), undefined)
})

test('online status uses one selected-source card, composes with member search and keeps group refresh scope', async t => {
  const scope = effectScope()
  t.after(() => scope.stop())
  const here = map('here')
  const foreign = map('foreign', { region_alternative: true, last_error: 'offline', level_names: [{ name: 'Needle' }] })
  const other = map('other', { author: 'Other', level_names: [{ name: 'Needle' }] })
  const catalog = [here, foreign, other]
  const query = ref('')
  const { cards, filters, visibility, tree } = scope.run(() => {
    const cards = useOnlineSourceCards(computed(() => onlineMapGroups(catalog, [])),
      item => matchesOnlineMap(item, query.value, item.name), item => item.name, item => item.latest_tag)
    const visibility = useListVisibility(query, { noData: () => 'empty', noQueryMatch: () => 'search', noStatusMatch: () => 'status' })
    const filters = visibility.fromCardTags(cards.selected, item => [mapCardStatus(item, [], catalog)])
    const tree = useSourceGroupTree(() => cards.visible.value.map(item => ({ item, sourceId: 'maps', sourceLabel: 'Maps', group: 'A', groupLabel: 'A' })),
      () => ({ ungrouped: { id: 'none', label: 'None' } }), () => visibility.forceExpand.value, filters.matches)
    tree.setOpenSources([])
    tree.setOpenGroups([])
    return { cards, filters, visibility, tree }
  })
  const group = () => tree.tree.value[0].groups[0]
  const notInstalled = 'overview.notInstalled'
  const cannotCheck = 'levelSet.cannotCheckUpdate'
  assert.deepEqual(filters.summary.value.map(({ key, count }) => [key, count]), [[notInstalled, 2]])
  assert.deepEqual(tree.groupsExpanded.value, [])

  cards.selectSource('foreign')
  assert.deepEqual(filters.summary.value.map(({ key, count }) => [key, count]), [[cannotCheck, 1], [notInstalled, 1]])
  query.value = 'needle'
  visibility.toggleStatus(notInstalled)
  assert.deepEqual(ids(group().items), ['other'])
  assert.deepEqual(ids(tree.itemsForRefresh(group())), ['foreign', 'other'])
  assert.deepEqual(tree.groupsExpanded.value, ['maps::group:a'])
  tree.setOpenGroups(['maps::group:a'])

  query.value = 'here'
  assert.deepEqual(tree.tree.value, [])
  assert.equal(visibility.emptyText(true, 0), 'search')
  assert.equal(filters.summary.value.length, 2)
  visibility.toggleStatus(cannotCheck)
  assert.deepEqual(ids(group().items), ['foreign'])
  assert.deepEqual(ids(tree.itemsForRefresh(group())), ['foreign'])

  cards.selectSource('here')
  await nextTick()
  assert.equal(visibility.activeStatus.value, null)
  assert.deepEqual(ids(group().items), ['here'])
  query.value = ''
  assert.deepEqual(tree.groupsExpanded.value, [])
  assert.deepEqual(tree.sourcesExpanded.value, [])
})

// Read production handlers rather than duplicating the switch/refresh decision in a fixture.
function handlers(view, names, environment) {
  const source = readFileSync(new URL(`../src/views/${view}OnlineView.vue`, import.meta.url), 'utf8')
  const script = parse(source).descriptor.scriptSetup.content
  const ast = ts.createSourceFile('view.ts', script, ts.ScriptTarget.Latest, true)
  const functions = names.map(name => ast.statements.find(node => ts.isFunctionDeclaration(node) && node.name.text === name).getText(ast))
  return new Function(...Object.keys(environment), `${stripTypeScriptTypes(functions.join('\n'))}\nreturn {${names.join(',')}}`)(...Object.values(environment))
}

test('Release-derived cards show the current localized changelog and fall back to their description', () => {
  const locale = ref('en')
  const { mapNote } = handlers('Maps', ['mapNote'], {
    locale, markdownSummary, packageReleaseBody, t: key => key, pickI18n: (_values, fallback) => fallback,
  })
  const item = map('preview', { release_derived: true, pending_catalog_commit: true, note: 'Map description',
    latest_release: { body: '# English\nFixed **the timer**\n\n# Français\nMinuteur corrigé' } })
  assert.equal(mapNote(item), 'Fixed the timer')
  locale.value = 'fr'
  assert.equal(mapNote(item), 'Minuteur corrigé')
  assert.equal(mapNote({ ...item, release_derived: false }), 'Map description')
  assert.equal(mapNote({ ...item, latest_release: { body: ' ' } }), 'Map description')
})

test('ordinary MOD refresh targets only the selected repository; switching bypasses the automatic replacement verdict, not confirmation', async () => {
  const cn = repo('cn'), foreign = mirror()
  const mods = { value: [{ repository_id: 'cn', replacement_repository_id: 'global', version: 'v9' }] }
  const [group] = modGroups(configFor([cn, foreign]), mods.value)
  const refreshes = [], details = [], previews = []
  const env = { groupOf: () => group, mods, repositoryStatus, repositoryInstallAction, t: key => key,
    isRefreshing: () => false, isReleaseRefreshing: () => false, installing: { value: {} },
    engine: { refreshOne: async (...args) => { refreshes.push(args) } },
    openDetail: (...args) => details.push(args), previewModRepository: (...args) => previews.push(args), closeDetail() {},
    detailRepo: { value: foreign }, INSTALL_LABELS: { refresh: 'common.action.refresh' }, statusOf: item => actions.repoStatus(item) }
  const actions = handlers('Mods', ['repoStatus', 'switchingSource', 'needsReleases', 'installLabel', 'installActionOf',
    'runCardAction', 'refreshModRepository', 'installFromDetail'], env)
  assert.equal(actions.installLabel(foreign), 'mapVersion.switchSource')
  actions.runCardAction(foreign)
  assert.deepEqual(details, [['global', 'install', undefined]])
  assert.deepEqual(previews, [])
  await actions.installFromDetail('v1.0', 'selected.zip')
  assert.deepEqual(previews, [[foreign, 'v1.0', 'selected.zip']])
  assert.equal(mods.value[0].repository_id, 'cn')
  const uncached = { ...foreign, cached_releases: [] }
  assert.equal(actions.installLabel(uncached), 'common.action.refresh')
  actions.runCardAction(uncached)
  assert.deepEqual(refreshes, [[uncached]])
})

for (const domain of ['Mods', 'Maps']) {
  test(`${domain} card and drawer install use the selected item's active Release request, not the whole refresh`, async t => {
    const item = domain === 'Mods' ? repo('cached') : map('cached', {
      latest_tag: 'v2.0', cached_releases: [release('v2.0', '2026-01-01')],
    })
    const state = createRefreshState(1), installing = ref({}), installs = []
    const { refreshing, queued, preparingSources, refreshingSources } = state
    state.beginBatch('full')
    t.after(() => {
      state.setItemFlag('other', false)
      state.setItemFlag(item.id, false)
      state.setQueuedFlag(item.id, false)
      state.setSourceFlag(item.source_id, false)
      preparingSources.value = false
      state.endBatch('full')
    })
    const env = { refreshing, queued, preparingSources, sourceRefreshing: refreshingSources, refreshingSources, installing,
      t: key => key, message: { error: text => assert.fail(text) } }
    let card, install
    if (domain === 'Mods') {
      const actions = handlers(domain, ['isRefreshing', 'isReleaseRefreshing', 'cardAction', 'installActionOf', 'installLabel',
        'switchingSource', 'needsReleases', 'installFromDetail'], {
        ...env, groupOf: () => ({ members: [item], installed: [] }), statusOf: entry => repositoryStatus(entry, []),
        repositoryInstallAction, INSTALL_LABELS: { install: 'install', refresh: 'refresh' },
        detailRepo: ref(item), closeDetail() {}, previewModRepository: (...args) => installs.push(args),
      })
      card = actions.cardAction
      install = () => actions.installFromDetail('v2.0', 'chosen.zip')
    } else {
      const actions = handlers(domain, ['isRefreshing', 'isReleaseRefreshing', 'isInstalling', 'actionOf', 'install', 'installFromDetail'], {
        ...env, sets: ref([]), maps: ref([item]), detailMap: ref(item), detailSelectedAsset: ref(null), mapCardAction, mapCardActionLabel, mapCardSwitchTarget,
        cachedInstallRelease, mapCatalogSelectionReady, mapName: map => map.name, setFlag: (flags, id, value) => { flags.value[id] = value },
        installRelease: (...args) => installs.push(args.slice(0, 3)),
      })
      card = actions.actionOf
      install = () => actions.installFromDetail('v2.0', 'chosen.zip')
    }
    const expected = domain === 'Mods' ? [item, 'v2.0', 'chosen.zip'] : [item.id, 'v2.0', 'chosen.zip']
    const ready = () => !card(item).disabled && !card(item).loading

    state.setItemFlag('other', true)
    state.setQueuedFlag(item.id, true)
    assert.equal(card(item).kind, 'install')
    assert.equal(ready(), true, 'queued with another item in flight can install the cached tag')
    assert.equal(card({ ...item, last_error: 'offline' }).disabled, true, 'refresh retry still respects the queue')
    await install()
    assert.deepEqual(installs, [expected])

    state.setQueuedFlag(item.id, false)
    state.setItemFlag(item.id, true)
    assert.equal(ready(), domain === 'Maps', 'a ready map uses the selected cached Release even while refreshing it')
    await install()
    assert.equal(installs.length, domain === 'Maps' ? 2 : 1)

    state.setItemFlag(item.id, false)
    assert.equal(ready(), true, 'completed entry is available while the batch is still busy')
    await install()
    assert.deepEqual(installs, Array(domain === 'Maps' ? 3 : 2).fill(expected))

    state.preparingSources.value = true
    state.setSourceFlag(item.source_id, true)
    assert.equal(ready(), true, 'source refresh alone does not block an available install')
    if (domain === 'Maps') {
      item.pending_catalog_commit = true
      assert.equal(ready(), true, 'an ordinary pending card delegates installation readiness to the shared flow')
      assert.equal(mapCatalogSelectionReady(item, 'v2.0'), false)
      await install()
      assert.deepEqual(installs[3], expected)
      item.preview_installable_tags = ['v2.0']
      item.release_derived = true
      assert.equal(mapCatalogSelectionReady(item, 'v2.0'), true)
      assert.equal(mapCatalogSelectionReady(item, 'v1.0'), false, 'a different version cannot borrow readiness')
      assert.equal(card({ ...item, last_error: 'offline' }).disabled, true, 'same source cannot be refreshed again yet')
    }
    const count = installs.length
    installing.value[item.id] = true
    assert.equal(ready(), false, 'an actual install still blocks duplicate actions')
    await install()
    assert.equal(installs.length, count)
  })
}

test('Release refresh animates active cards, not grouped source headers or the batch button', () => {
  const component = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')
  const card = component('components/OnlineCard.vue')
  assert.match(card, /:loading="refreshing && !action.loading" :disabled="refreshDisabled \|\| refreshing \|\| action.loading"/)
  assert.match(card, /v-if="refreshing && !sourceChoice && !action.loading" class="online-refresh-spin"/)
  for (const [domain, item] of [['Mods', 'repo'], ['Maps', 'map']]) {
    const view = component(`views/${domain}OnlineView.vue`)
    const cards = [...view.matchAll(/<OnlineCard\b([\s\S]*?)\/>/g)]
    assert.ok(cards.length)
    for (const [, template] of cards) {
      assert.ok(template.includes(`:refreshing="isReleaseRefreshing(${item})" :refresh-disabled="isRefreshing(${item})"`))
    }
    assert.doesNotMatch(view, /:loading="groupRefreshing|online-refresh-spin/)
  }
  assert.doesNotMatch(component('components/SourceDirectory.vue'), /<n-spin|:loading=|online-refresh-spin/)
})

test('both timeline title rows consolidate source progress and delegate retry to the existing refresh actions', () => {
  const component = path => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8')
  for (const [domain, sort, refreshAll] of [
    ['Mods', 'modSortMode', 'refreshAll'], ['Maps', 'mapSortMode', 'refreshAll({ force: true })'],
  ]) {
    const view = component(`views/${domain}OnlineView.vue`)
    const title = view.match(/<Teleport to="#page-header-title-extra" defer>([\s\S]*?)<\/Teleport>/)[1]
    assert.match(title, /<HeaderStatusFilters[^>]*\/>\s*<OnlineSourceFeedback/)
    assert.ok(title.includes(`v-if="${sort} === 'time'" :nodes="tree"`))
    assert.ok(title.includes('@refresh="refreshSource"'))
    assert.ok(title.includes(`@refresh-all="${refreshAll}"`))
    assert.equal(view.match(/<OnlineSourceFeedback/g).length, 1)
    assert.ok(view.includes(`<PageLoading :show="${sort} !== 'time' && pageLoading">`))
  }
  const feedback = component('components/OnlineSourceFeedback.vue')
  assert.equal(feedback.match(/class="online-refresh-spin"/g).length, 1)
  assert.match(feedback, /v-if="failures.length \|\| show"/)
  assert.match(feedback, /v-for="node in failures"/)
  assert.match(feedback, /@click="emit\('refresh', node\)"/)
  assert.match(feedback, /@click="emit\('refreshAll'\)"/)
  assert.doesNotMatch(feedback, /source-loading|<n-alert/)
})

test('map group refresh excludes cross-region choices but explicit single refresh takes exactly the selected item', async () => {
  const here = map('here'), foreign = map('foreign', { region_alternative: true })
  const calls = []
  const actions = handlers('Maps', ['refresh', 'refreshGroup'], {
    refreshingAll: { value: false }, groupRefreshing: () => false, isRefreshing: () => false, isInstalling: () => false,
    itemsForRefresh: group => group.items,
    refreshReleases: async (...args) => { calls.push(args); return { errors: [] } },
  })
  await actions.refreshGroup({ items: [here, foreign] })
  await actions.refreshGroup({ items: [foreign] })
  await actions.refresh(foreign)
  assert.deepEqual(calls, [[[here]], [[foreign], { trigger: 'single' }]])
})

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')

test('all four list headers use the same native toggle buttons and pressed state', () => {
  const component = read('src/components/HeaderStatusFilters.vue')
  assert.match(component, /<button v-for=.*type="button"/)
  assert.match(component, /:aria-pressed="active === entry.key"/)
  assert.match(component, /@click="emit\('toggle', entry.key\)"/)
  assert.match(component, /:focus-visible/)
  for (const name of ['ModsOnlineView', 'MapsOnlineView', 'ModsLocalView', 'LevelsView']) {
    const view = read(`src/views/${name}.vue`)
    assert.match(view, /<HeaderStatusFilters :entries="\w+" :active="activeStatus"[\s\S]*?@toggle="visibility.toggleStatus"/)
  }
})

test('online grouped and timeline modes read the same card status and leave status-tag links intact', () => {
  for (const [name, item, searched, visible, relation, navigate] of [
    ['Mods', 'repo', 'searchedRepos', 'visibleRepositories', 'repoRelationTag', 'openInLocalMods'],
    ['Maps', 'map', 'searchedMaps', 'filteredMaps', 'mapRelationTag', 'openInLevelSets'],
  ]) {
    const view = read(`src/views/${name}OnlineView.vue`)
    assert.ok(view.includes(`visibility.fromCardTags(selected, ${item} =>`))
    assert.ok(view.includes(`const dependency = ${relation}(${item})`))
    assert.ok(view.includes(`:status-text="t(statusOf(${item}).text)"`))
    assert.ok(view.includes(`@status-click="${navigate}(${item})"`))
    assert.ok(view.includes(`const ${visible} = computed(() => ${searched}.value.filter(matchesStatus))`))
    assert.match(view, new RegExp(`const timeCards = computed\\(\\(\\) => [^\\n]*${visible}\\.value`))
    assert.match(view, /useSourceGroupTree\([\s\S]*?\(\) => visibility.forceExpand.value,\s+matchesStatus/)
    assert.match(view, /search.value = ''\s+activeStatus.value = null\s+if/)
    assert.match(view, /:description="emptyDescription"/)
  }
})

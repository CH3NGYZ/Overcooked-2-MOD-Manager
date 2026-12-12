import assert from 'node:assert/strict'
import test from 'node:test'
import { sortSourceGroupsByTime } from '../src/onlineGlobalGroups.ts'

function item(name, timestamp, highlight = true) {
  return { name, time: timestamp === null ? null : { timestamp, source: 'tag-created', highlight } }
}

function source(id, label, groups, flat = false) {
  return { id, label, count: groups.reduce((sum, group) => sum + group.items.length, 0), flat, groups }
}

function group(sourceId, key, label, items) {
  return { key: `${sourceId}::${key}`, label, items }
}

test('time mode globally sorts groups and their cards across source buckets', () => {
  const tree = [
    source('first', 'First source', [
      group('first', 'a', 'Alpha', [item('Alpha old', 1), item('Alpha new', 3)]),
      group('first', 'b', 'Beta', [item('Beta', 2)]),
    ]),
    source('second', 'Second source', [group('second', 'c', 'Gamma', [item('Gamma', 4)])]),
  ]

  const result = sortSourceGroupsByTime(tree, entry => entry.time)
  assert.deepEqual(result.map(row => `${row.sourceId}:${row.label}`), [
    'second:Gamma', 'first:Alpha', 'first:Beta',
  ])
  assert.deepEqual(result[1].items.map(entry => entry.name), ['Alpha new', 'Alpha old'])
})

test('shared mapset tag time sorts its group but remains distinct from highlight eligibility', () => {
  const tree = [
    source('unknown', 'Unknown', [group('unknown', 'g', 'Unknown', [item('Unknown', null)])]),
    source('shared', 'Shared source', [group('shared', 'g', 'Shared', [item('Shared tag', 5, false)])]),
    source('recent', 'Recent source', [group('recent', 'g', 'Recent', [item('Recent', 6)])]),
  ]

  const result = sortSourceGroupsByTime(tree, entry => entry.time)
  assert.deepEqual(result.map(row => row.sourceId), ['recent', 'shared', 'unknown'])
  assert.equal(result[1].time.highlight, false)
})

test('equal timestamps keep source and declaration order stable', () => {
  const tree = [
    source('first', 'First', [group('first', 'one', 'One', [item('One', 4)])]),
    source('second', 'Second', [group('second', 'two', 'Two', [item('Two', 4)])]),
  ]

  assert.deepEqual(sortSourceGroupsByTime(tree, entry => entry.time).map(row => row.sourceId), ['first', 'second'])
})

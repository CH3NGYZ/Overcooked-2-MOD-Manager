import assert from 'node:assert/strict'
import test from 'node:test'
import { matchesOnlineMap } from '../src/mapSearch.ts'

const breakfast = {
  name: '“馋猫”早餐铺',
  level_set_name: 'Breakfast Shop',
  level_set_name_zh: '馋猫早餐铺',
  author: '地图作者',
  repository: 'BreakfastMaps',
  level_names: [
    { name: 'chanmao_1', name_zh: '包子管饱喝粥养胃' },
    { name: 's_chanmao_2', name_zh: '请选择你的主食' },
    { name: 's_chanmao_3', name_zh: '咪香晨食坊' },
    { name: 'EnglishOnly' },
  ],
}

test('searches member stage titles in Chinese and English independently of the display language', () => {
  assert.equal(matchesOnlineMap(breakfast, '请选择你的主食', 'Breakfast Shop'), true)
  assert.equal(matchesOnlineMap(breakfast, '  ChanMao_2  ', '“馋猫”早餐铺'), true)
  assert.equal(matchesOnlineMap(breakfast, 'englishonly', '“馋猫”早餐铺'), true)
  assert.equal(matchesOnlineMap(breakfast, '午餐', '“馋猫”早餐铺'), false)
})

test('preserves ordinary searches for entries without stage titles', () => {
  const oldMap = { ...breakfast, level_names: undefined }
  assert.equal(matchesOnlineMap(oldMap, '馋猫早餐铺', 'Breakfast Shop'), true)
  assert.equal(matchesOnlineMap(oldMap, 'BreakfastMaps', 'Breakfast Shop'), true)
  assert.equal(matchesOnlineMap(oldMap, '    ', 'Breakfast Shop'), true)
  assert.equal(matchesOnlineMap(oldMap, '请选择你的主食', 'Breakfast Shop'), false)
})

test('search uses current stage metadata after a map refresh', () => {
  const refreshed = { ...breakfast, level_names: [{ name: 'new_chanmao', name_zh: '早餐新品试吃' }] }
  assert.equal(matchesOnlineMap(refreshed, '请选择你的主食', 'Breakfast Shop'), false)
  assert.equal(matchesOnlineMap(refreshed, '新品试吃', 'Breakfast Shop'), true)
})

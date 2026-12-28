import assert from 'node:assert/strict'
import test from 'node:test'
import { readFileSync } from 'node:fs'

const resources = readFileSync(
  new URL('../src-tauri/resources/mods.toml', import.meta.url),
  'utf8',
).replace(/\r\n/g, '\n')

/** 当前策略：失败保留节点并清空卡片，只有显式选择内置开关才用内置源。 */

test('内置索引只声明子源、自身没有仓库', () => {
  assert.ok(
    resources.includes('[[mod_sources]]'),
    '内置索引应当声明子源',
  )
  assert.ok(
    !/^\[\[mods\]\]/m.test(resources),
    '内置索引不应直接包含仓库（仓库在子源文件里）',
  )
})

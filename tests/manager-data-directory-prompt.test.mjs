import assert from 'node:assert/strict'
import test from 'node:test'
import { LOCALE_CODES } from '../src/locale/types.ts'
import messages from '../src/locale/tools/dataDirectoryNative.json' with { type: 'json' }

test('native configuration directory messages cover every supported language', () => {
  for (const [key, translations] of Object.entries(messages)) {
    assert.deepEqual(Object.keys(translations).sort(), [...LOCALE_CODES].sort(), key)
    for (const [locale, text] of Object.entries(translations)) assert.ok(text.trim(), `${key}: ${locale}`)
  }
})

test('unavailable directory copy distinguishes retrying, using existing data and starting fresh', () => {
  for (const locale of LOCALE_CODES) {
    assert.notEqual(messages.chooseAnother[locale], messages.retry[locale])
    assert.notEqual(messages.invalidReplacementBody[locale], messages.invalidBody[locale])
    assert.match(messages.unavailableBody[locale], /OC2ModManagerData/)
    assert.match(messages.invalidReplacementBody[locale], /OC2ModManagerData/)
  }
  assert.match(messages.unavailableBody['zh-CN'], /恢复访问后重试。\n\n.*名为 OC2ModManagerData.*原配置.*空文件夹.*默认设置.*不会移动或删除原有数据/)
  assert.match(messages.invalidReplacementBody['zh-CN'], /名为 OC2ModManagerData.*可写.*原配置.*为空.*不要选择快捷方式/)
})

test('fresh configuration confirmation distinguishes new settings from unchanged files', () => {
  assert.equal(messages.freshTitle['zh-CN'], '使用默认设置启动？')
  assert.equal(messages.startFresh['zh-CN'], '使用默认设置')
  assert.match(messages.freshBody['zh-CN'], /不会沿用.*旧设置.*安装清单.*原有数据不会被移动或删除.*游戏目录中的文件也不会改动/)
})

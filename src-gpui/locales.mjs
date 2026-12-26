import { writeFileSync } from 'node:fs'
import { buildMessages } from '../src/locale/catalog.ts'
import { LOCALE_CODES } from '../src/locale/types.ts'
import { tutorialSections } from '../src/tutorial/steps.ts'
import { localesByHeading } from '../src/markdownLanguages.ts'
import native from './native.json' with { type: 'json' }

// Use the same domain merge order and nested keys as the original interface.
function flatten(tree, prefix = '', result = {}) {
  for (const [key, value] of Object.entries(tree)) {
    const tag = prefix + key
    if (typeof value === 'string') result[tag] = value
    else flatten(value, tag + '.', result)
  }
  return result
}

const catalog = Object.fromEntries(LOCALE_CODES.map(code => [code, flatten(buildMessages(code))]))
for (const [key, translations] of Object.entries(native)) {
  for (const code of LOCALE_CODES) {
    if (!translations[code]) throw new Error(`Missing native translation: ${key} (${code})`)
    catalog[code]['native.' + key] = translations[code]
  }
}
writeFileSync(process.argv[2], JSON.stringify(catalog))
writeFileSync(process.argv[2] + '.headings', JSON.stringify(Object.fromEntries(localesByHeading)))

const sections = tutorialSections.map(({ id, titleKey, steps }) => ({
  id, titleKey,
  steps: steps.filter(step => !step.when || process.env.CARGO_CFG_TARGET_OS === 'macos')
    .map(({ id, titleKey, bodyKey, route, placement, padding, cardWidth }) =>
      ({ id, titleKey, bodyKey, route, placement, padding, cardWidth })),
}))
writeFileSync(process.argv[2] + '.tutorial', JSON.stringify(sections))

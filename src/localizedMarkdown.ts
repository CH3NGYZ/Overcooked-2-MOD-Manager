import type { Locale } from './locale/types.ts'
import { markdownHeadingSections } from './markdown.ts'
import { localesByHeading, normalizeHeading } from './markdownLanguages.ts'

/** 每个语言段独立渲染；引用式链接的定义也应写在同一语言段。 */
export function selectLocalizedMarkdown(source: string, locale: Locale, mode: 'strict' | 'package' = 'strict'): string {
  if (!source.trim()) return mode === 'package' ? source : ''
  for (const depth of mode === 'package' ? [1, 2] as const : [1] as const) {
    const sections = markdownHeadingSections(source, depth).map(({ heading, body }) => ({
      language: localesByHeading.get(normalizeHeading(heading)), body,
    }))
    if (!sections.some(section => section.language)) continue
    const matching = sections.filter(section => section.language?.locale === locale && section.body.trim())
    const named = mode === 'package' ? matching.find(section => section.language?.isCode === false) : undefined
    return (named ?? matching[0])?.body ?? (mode === 'package' ? source : '')
  }
  return source
}

import type { Locale } from './locale/types.ts'
import { selectLocalizedMarkdown } from './localizedMarkdown.ts'
import type { AppUpdateInfo } from './types.ts'

export function updateNotesForLocale(
  update: Pick<AppUpdateInfo, 'body' | 'changelog'> | null,
  locale: Locale,
): { version?: string; notes: string }[] {
  if (!update) return []
  if (update.changelog?.length) {
    return update.changelog.map(({ version, notes }) => ({ version, notes: selectLocalizedMarkdown(notes, locale) }))
  }
  return [{ notes: selectLocalizedMarkdown(update.body ?? '', locale) }]
}

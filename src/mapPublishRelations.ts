import type { MapFileConflict, PublishConflictSpec, RelationKind, ReleaseRelationOverride, RepositoryRelation } from './types.ts'
import { formatVersionSpec, parseVersionSpec, versionMatches } from './versionSpec.ts'
import { pickReleaseRelationOverride } from './modRelations.ts'

export const RELATION_KINDS: readonly RelationKind[] = ['requires', 'compatible', 'conflicts']
export interface RelationRow { guid: string; range: string; prerelease?: boolean; optional?: boolean; location?: string }
export type RelationTables = Record<RelationKind, RelationRow[]> & { fileConflicts: MapFileConflict[] }
export type PublishRelationOverride = RelationTables & { version: string }
export const recordToRows = (record: Record<string, string>): RelationRow[] =>
  Object.entries(record).map(([guid, range]) => ({ guid, range }))
export const emptyRelationTables = (): RelationTables => ({ requires: [], compatible: [], conflicts: [], fileConflicts: [] })

export function readConflicts(record: Record<string, PublishConflictSpec>) {
  const { conflicts, fileConflicts } = emptyRelationTables()
  for (const [target, spec] of Object.entries(record)) {
    if (typeof spec === 'string') {
      conflicts.push({ guid: target, range: spec })
    } else if ('filepath' in spec) {
      fileConflicts.push({ ...spec, filename: target })
    } else {
      const bounds = [spec.min_version && '>=' + spec.min_version, spec.max_version && '<=' + spec.max_version]
      conflicts.push({ guid: target, range: spec.version || bounds.filter(Boolean).join(','),
        location: spec.location, prerelease: spec.prerelease })
    }
  }
  return { conflicts, fileConflicts }
}

const cleanFileConflict = ({ filename, filepath, hash }: MapFileConflict): MapFileConflict =>
  ({ filename: filename.trim(), filepath: filepath.trim(), hash: hash?.trim() || undefined })

export function writeConflicts(tables: RelationTables): Record<string, PublishConflictSpec> {
  const guids = tables.conflicts.map(row => {
    const version = formatVersionSpec(row.range) || '*'
    const location = row.location?.trim() || undefined
    return [row.guid.trim(), location || row.prerelease !== undefined
      ? { version, location, prerelease: row.prerelease } : version] as const
  })
  const files = tables.fileConflicts.map(row => {
    const { filename, ...fields } = cleanFileConflict(row)
    return [filename, fields] as const
  })
  return Object.fromEntries([...guids, ...files])
}

export function relationsToRecord(rows: readonly RelationRow[]): Record<string, string> {
  return Object.fromEntries(rows.filter(row => row.guid.trim()).map(row =>
    [row.guid.trim(), formatVersionSpec(row.range) || '*']))
}

export function overrideDrafts(entries: readonly ReleaseRelationOverride[] = []): PublishRelationOverride[] {
  return entries.map(entry => {
    const tables = emptyRelationTables()
    for (const relation of entry.relations) {
      tables[relation.kind ?? 'requires'].push({ guid: relation.guid, range: relation.version ?? '',
        prerelease: relation.prerelease, optional: relation.optional, location: relation.location })
    }
    tables.fileConflicts = (entry.file_conflicts ?? []).map(row => ({ ...row }))
    return { version: entry.version, ...tables }
  })
}

export function buildOverrides(entries: readonly PublishRelationOverride[]): ReleaseRelationOverride[] {
  return entries.map(entry => ({ version: formatVersionSpec(entry.version),
    relations: RELATION_KINDS.flatMap(kind => entry[kind].map((row): RepositoryRelation => ({
      kind, guid: row.guid.trim(), version: formatVersionSpec(row.range),
      prerelease: row.prerelease, optional: row.optional,
      location: row.location?.trim() || undefined,
    }))),
    ...(entry.fileConflicts.length ? { file_conflicts: entry.fileConflicts.map(cleanFileConflict) } : {}),
  }))
}

function isExactAsset(entry: PublishRelationOverride, version: string): boolean {
  const clauses = parseVersionSpec(entry.version)
  return clauses?.length === 1 && clauses[0]?.op === '==' && versionMatches(entry.version, version)
}

/** 弹窗只编辑副本；打开或取消不能插入覆盖，也不能改变声明顺序。 */
export function assetRelationOverride(
  defaults: RelationTables, entries: readonly PublishRelationOverride[], version: string,
): PublishRelationOverride {
  const selected = pickReleaseRelationOverride(buildOverrides(entries), version)
    ?? buildOverrides([{ version: '', ...defaults }])[0]!
  return overrideDrafts([{ ...selected, version: `==${version}` }])[0]!
}

/** 只替换该资产的等值声明；null 恢复继承，宽区间和兄弟版本始终保留。 */
export function withAssetRelations(
  entries: readonly PublishRelationOverride[], version: string, tables: RelationTables | null,
): PublishRelationOverride[] {
  const remaining = entries.filter(entry => !isExactAsset(entry, version))
  // 前置处理同下限优先级，复制行以隔离关闭后的弹窗草稿。
  return tables ? [{ version: `==${version}`,
    requires: tables.requires.map(row => ({ ...row })),
    compatible: tables.compatible.map(row => ({ ...row })),
    conflicts: tables.conflicts.map(row => ({ ...row })),
    fileConflicts: tables.fileConflicts.map(row => ({ ...row })),
  }, ...remaining] : remaining
}

/** 返回界面字段标识；版本区间的解析复用唯一实现，不在发布页另造语法。 */
export function relationIssue(defaults: RelationTables, overrides: readonly PublishRelationOverride[]): string | null {
  const tableIssue = (tables: RelationTables, prefix: string) => {
    for (const kind of RELATION_KINDS) {
      const seen = new Set<string>()
      for (const [index, row] of tables[kind].entries()) {
        const guid = row.guid.trim().toLowerCase()
        const splitGuid = prefix !== 'relation-default' && kind === 'conflicts'
        const identity = splitGuid ? JSON.stringify([guid, row.prerelease, row.location?.trim().toLowerCase()]) : guid
        if (!guid || seen.has(identity)) return `${prefix}-${kind}-${index}-guid`
        seen.add(identity)
        if (parseVersionSpec(row.range) === null) return `${prefix}-${kind}-${index}-range`
      }
    }
    const reserved = new Set(tables.conflicts.map(row => row.guid.trim().toLowerCase()))
    for (const [index, row] of tables.fileConflicts.entries()) {
      const { filename, filepath, hash } = cleanFileConflict(row)
      const field = `${prefix}-file-conflicts-${index}`
      if (!filename || /[\\/:]/.test(filename) || reserved.has(filename.toLowerCase())) return field + '-filename'
      reserved.add(filename.toLowerCase())
      if (!filepath) return field + '-filepath'
      if (hash && !/^[a-f0-9]{64}$/i.test(hash)) return field + '-hash'
    }
    return null
  }
  const globalIssue = tableIssue(defaults, 'relation-default')
  if (globalIssue) return globalIssue
  for (const [index, entry] of overrides.entries()) {
    const prefix = `relation-override-${index}`
    const range = parseVersionSpec(entry.version)
    if (!range?.length || (!entry.fileConflicts.length && !RELATION_KINDS.some(kind => entry[kind].length))) return `${prefix}-version`
    const issue = tableIssue(entry, prefix)
    if (issue) return issue
  }
  return null
}

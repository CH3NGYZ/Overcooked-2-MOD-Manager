import type { MapFileConflict, MapPublishMetadata, PublishGuidSpec, RelationKind, ReleaseRelationOverride, RepositoryRelation } from './types.ts'
import { foldVersionBounds, formatVersionSpec, parseVersionSpec, versionMatches } from './versionSpec.ts'
import { pickReleaseRelationOverride } from './modRelations.ts'
import { normalizeMapId, PLUGIN_DIRECTORY, RELATION_TARGETS, relationLocationKey, relationLocations, relationTarget, relationTargetKey, relationTargetValue, type RelationTarget } from './relationTarget.ts'

export const RELATION_KINDS: readonly RelationKind[] = ['requires', 'compatible', 'conflicts']
export interface RelationRow extends Pick<RepositoryRelation, RelationTarget | 'prerelease' | 'optional' | 'hash' | 'group' | 'install_by_default'> {
  range: string
  location?: string[]
}
export type RelationTables = Record<RelationKind, RelationRow[]> & { fileConflicts: MapFileConflict[] }
export type PublishRelationOverride = RelationTables & { version: string }
function legacyGuidRow(guid: string, spec: PublishGuidSpec): RelationRow {
  if (typeof spec === 'string') return { guid, range: spec }
  return { guid, range: spec.version?.trim() || foldVersionBounds(spec.min_version, spec.max_version),
    location: spec.location === undefined ? undefined : [...relationLocations(spec.location)],
    prerelease: spec.prerelease, optional: spec.optional }
}

export const recordToRows = (record: Record<string, PublishGuidSpec>): RelationRow[] =>
  Object.entries(record).map(([guid, spec]) => legacyGuidRow(guid, spec))
export const emptyRelationTables = (): RelationTables => ({ requires: [], compatible: [], conflicts: [], fileConflicts: [] })

export const allowsTarget = (kind: RelationKind, target: RelationTarget) =>
  target !== 'filename' || kind !== 'compatible'
export const allowsLocation = (kind: RelationKind, target: RelationTarget) =>
  kind === 'conflicts' || (kind === 'requires' && target === 'filename')
export const allowsDependencyGroup = (kind: RelationKind, target: RelationTarget) =>
  kind === 'requires' && target === 'guid'

const cleanPath = (path: string) => path.trim().replaceAll('\\', '/')
const cleanLocations = (row: RelationRow) => row.location?.map(cleanPath).filter(Boolean) ?? []

function isRelativePath(path: string) {
  return !/[:\p{Cc}]/u.test(path) && path.split('/').every(part => part && !/[. ]$/.test(part))
}

const validFilename = (name: string) => !/[\\/]/.test(name) && isRelativePath(name)
const isDll = (name: string) => /\.dll(?:\.disabled)?$/i.test(name)

function inPluginDirectory(path: string) {
  return path.toLowerCase().startsWith(`${PLUGIN_DIRECTORY.toLowerCase()}/`)
}

function targetValue(row: RelationRow, target: RelationTarget) {
  const value = relationTargetValue(row, target)
  return target === 'mapid' ? normalizeMapId(value) ?? value : value
}

function targetKey(kind: RelationKind, row: RelationRow) {
  const target = relationTarget(row)
  return JSON.stringify([target, relationTargetKey(row, target), row.prerelease, !!row.optional,
    relationLocationKey(kind, target, row.location), row.hash?.trim().toLowerCase() || undefined, row.group?.trim() || undefined])
}

function rowFromRelation({ guid, mapid, filename, hash, version, prerelease, optional, location, group, install_by_default }: RepositoryRelation): RelationRow {
  return { guid, mapid, filename, hash, range: version ?? '', prerelease, optional, group, install_by_default,
    location: location === undefined ? undefined : [...relationLocations(location)] }
}

function tablesFromRelations(relations: readonly RepositoryRelation[] = []): RelationTables {
  const tables = emptyRelationTables()
  for (const relation of relations) tables[relation.kind ?? 'requires'].push(rowFromRelation(relation))
  return tables
}

export function readRelationTables(metadata: MapPublishMetadata | null): RelationTables {
  const tables = tablesFromRelations(metadata?.relations)
  function addLegacy(kind: RelationKind, row: RelationRow) {
    const key = targetKey(kind, row)
    if (!tables[kind].some(other => targetKey(kind, other) === key
      && formatVersionSpec(other.range) === formatVersionSpec(row.range))) tables[kind].push(row)
  }
  for (const kind of ['requires', 'compatible'] as const) {
    for (const row of recordToRows(metadata?.[kind] ?? {})) addLegacy(kind, row)
  }
  for (const [guid, spec] of Object.entries(metadata?.conflicts ?? {})) {
    if (typeof spec !== 'string' && 'filepath' in spec) {
      tables.fileConflicts.push({ ...spec, filename: guid })
    } else addLegacy('conflicts', legacyGuidRow(guid, spec))
  }
  return tables
}

const cleanFileConflict = ({ filename, filepath, hash }: MapFileConflict): MapFileConflict =>
  ({ filename: filename.trim(), filepath: filepath.trim(), hash: hash?.trim() || undefined })

function buildRelations(tables: RelationTables): RepositoryRelation[] {
  return RELATION_KINDS.flatMap(kind => tables[kind].map((row): RepositoryRelation => {
    const target = relationTarget(row)
    const location = cleanLocations(row)
    const hash = row.hash?.trim().toLowerCase()
    const group = row.group?.trim()
    return {
      kind, [target]: targetValue(row, target),
      ...(allowsDependencyGroup(kind, target) && group && { group,
        ...(row.install_by_default !== undefined && { install_by_default: row.install_by_default }),
      }),
      ...(target === 'filename' && hash && { hash }),
      ...(target !== 'filename' && { version: formatVersionSpec(row.range) || '*' }),
      ...(target !== 'filename' && row.prerelease !== undefined && { prerelease: row.prerelease }),
      ...(kind === 'requires' && row.optional && { optional: true }),
      ...(allowsLocation(kind, target) && location.length && { location }),
    }
  }))
}

export function buildRelationFields(tables: RelationTables): Pick<MapPublishMetadata, RelationKind | 'relations'> {
  const files = tables.fileConflicts.map(row => {
    const { filename, ...fields } = cleanFileConflict(row)
    return [filename, fields] as const
  })
  // All GUID, MapID and filename rows share the canonical array. The old map still carries exact-path file rules.
  return { relations: buildRelations(tables), requires: {}, compatible: {},
    conflicts: Object.fromEntries(files) }
}

export function overrideDrafts(entries: readonly ReleaseRelationOverride[] = []): PublishRelationOverride[] {
  return entries.map(entry => ({ version: entry.version, ...tablesFromRelations(entry.relations),
    fileConflicts: (entry.file_conflicts ?? []).map(row => ({ ...row })),
  }))
}

export function buildOverrides(entries: readonly PublishRelationOverride[]): ReleaseRelationOverride[] {
  return entries.map(entry => ({ version: formatVersionSpec(entry.version), relations: buildRelations(entry),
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
  const copyRows = (rows: RelationRow[]) => rows.map(row => ({ ...row, location: row.location?.slice() }))
  // 前置处理同下限优先级，复制行以隔离关闭后的弹窗草稿。
  return tables ? [{ version: `==${version}`,
    requires: copyRows(tables.requires),
    compatible: copyRows(tables.compatible),
    conflicts: copyRows(tables.conflicts),
    fileConflicts: tables.fileConflicts.map(row => ({ ...row })),
  }, ...remaining] : remaining
}

/** 返回界面字段标识；版本区间的解析复用唯一实现，不在发布页另造语法。 */
export function relationIssue(defaults: RelationTables, overrides: readonly PublishRelationOverride[]): string | null {
  const tableIssue = (tables: RelationTables, prefix: string) => {
    const groups = new Map<string, { optional: boolean; hasDefault: boolean; guids: Set<string> }>()
    for (const kind of RELATION_KINDS) {
      const seen = new Set<string>()
      for (const [index, row] of tables[kind].entries()) {
        const field = `${prefix}-${kind}-${index}`
        const target = relationTarget(row)
        const value = relationTargetValue(row, target)
        const key = targetKey(kind, row)
        if (RELATION_TARGETS.filter(type => row[type] !== undefined).length !== 1 || !value || /\p{Cc}/u.test(value)
          || !allowsTarget(kind, target) || seen.has(key)) return `${field}-${target}`
        seen.add(key)

        const groupText = row.group ?? ''
        const group = groupText.trim()
        if (group || row.install_by_default !== undefined || /\p{Cc}/u.test(groupText)) {
          if (!allowsDependencyGroup(kind, target)) return `${field}-${target}`
          if (!group || /\p{Cc}/u.test(groupText)) return `${field}-group`
          if (new TextEncoder().encode(value).length > 256 || /\p{Cc}/u.test(row.guid!)) return `${field}-${target}`
          const guid = relationTargetKey(row, 'guid')
          const members = groups.get(group) ?? { optional: !!row.optional, hasDefault: false, guids: new Set<string>() }
          if (members.guids.has(guid)) return `${field}-${target}`
          if (members.optional !== !!row.optional || (members.hasDefault && row.install_by_default)) return `${field}-group`
          members.guids.add(guid)
          members.hasDefault ||= !!row.install_by_default
          groups.set(group, members)
        }

        if (target === 'mapid' && !normalizeMapId(value)) return `${field}-${target}`
        const range = parseVersionSpec(row.range)
        const hash = row.hash?.trim()
        if (hash && (target !== 'filename' || !/^[a-f0-9]{64}$/i.test(hash))) return `${field}-hash`
        if (target === 'filename') {
          if (!validFilename(value) || /[<>"|?*]/.test(value) || range?.length !== 0 || row.prerelease !== undefined) return `${field}-${target}`
        } else if (!range) return `${field}-range`

        if (!allowsLocation(kind, target)) {
          if (row.location?.length) return `${field}-${target}`
          continue
        }
        if (cleanLocations(row).some(directory => !isRelativePath(directory) || (target === 'filename'
          && directory.toLowerCase() !== PLUGIN_DIRECTORY.toLowerCase() && !inPluginDirectory(directory)))) return `${field}-location`
      }
    }
    const fileNames = new Set<string>()
    for (const [index, row] of tables.fileConflicts.entries()) {
      const { filename, filepath, hash } = cleanFileConflict(row)
      const field = `${prefix}-file-conflicts-${index}`
      const path = cleanPath(filepath)
      if (!validFilename(filename) || isDll(filename) || fileNames.has(filename.toLowerCase())) return field + '-filename'
      fileNames.add(filename.toLowerCase())
      if (!isRelativePath(path) || !inPluginDirectory(path) || isDll(path)
        || (!hash && path.split('/').at(-1)?.toLowerCase() !== filename.toLowerCase())) return field + '-filepath'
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

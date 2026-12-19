import type { BundledDllDisplay, ChangeAction, ChangeActionKind, ChangeActionReason, ChangeLabel, ChangeNode, ChangePlan, ChangePreparationItem, ChangePreparationProgress, ChangePresentationKind, DiagnosticStep } from './types'
import type { DeepReadonly } from 'vue'
import { levelSetDisplayName } from '../levelSetStatus.ts'
import { isPackageAction } from './types.ts'
import { mapBundleLabel } from '../mapBundleLabel.ts'
import { relationTarget, relationTargetKey, relationTargetValue } from '../relationTarget.ts'

export const changeStatusKey = (nodeId: string, memberKey?: string | null) => JSON.stringify([nodeId, memberKey ?? null])

function versionPair(from?: string | null, to?: string | null) {
  if (from || to) return { from, to }
}

export function changePlanLabels(
  plan: DeepReadonly<ChangePlan>, progress?: DeepReadonly<ChangePreparationProgress> | null,
  pickName: (map: ChangeLabel['name_i18n'], fallback: string) => string = (_, label) => label, locale = 'en',
) {
  const nodes = new Map<string, string>()
  const display = (item: DeepReadonly<ChangeLabel>) => pickName(item.name_i18n, item.label).trim()
  for (const item of [...plan.roots, ...plan.nodes]) {
    const label = 'kind' in item && item.kind === 'map' && !item.name_i18n
      ? levelSetDisplayName({ name: item.label, name_zh: item.map_name_zh, dir_name: item.map_dir_name ?? '' }, locale)
      : display(item)
    if (label) nodes.set(item.node_id, label)
  }
  // A later solve may discover new work. Use the progress label only if the
  // current trusted plan doesn't already know this item.
  for (const { node_id, label } of progress?.items ?? []) {
    if (!nodes.has(node_id) && label.trim()) nodes.set(node_id, label.trim())
  }
  const relations = new Map(Object.entries(plan.relation_labels ?? {}).map(([guid, label]) => [guid, display(label)]))
  return { nodes, locale, dependency: (guid: string) => relations.get(guid.trim().toLowerCase()) || guid }
}
export type ChangePlanNames = ReturnType<typeof changePlanLabels>

function namedPlugin(path: string | null | undefined) {
  const name = path?.trim().split(/[\\/]/).pop()
  return path && name && /\.dll(?:\.disabled)?$/i.test(name) ? { name: name.replace(/\.disabled$/i, ''), path } : undefined
}

function relatedLabels(ids: readonly string[], nodeId: string, labels: ReadonlyMap<string, string>) {
  return [...new Set(ids.filter(id => id !== nodeId).map(id => labels.get(id)).filter((label): label is string => !!label))]
}

function describeReasons(reasons: readonly DeepReadonly<ChangeActionReason>[], nodeId: string, { nodes, dependency }: ReturnType<typeof changePlanLabels>) {
  const seen = new Set<string>()
  return reasons.flatMap(({ kind, related_node_ids, target_guid, requirement, prerelease, condition_on_related }) => {
    const related = relatedLabels(related_node_ids, nodeId, nodes)
    if (!related.length && target_guid?.trim()) related.push(dependency(target_guid))
    if (kind !== 'requested' && !related.length) return []
    const conditionOnRelated = condition_on_related === true
    const key = JSON.stringify([kind, related, requirement || null, prerelease ?? null, conditionOnRelated])
    if (seen.has(key)) return []
    seen.add(key)
    return [{ key, kind, related, requirement, prerelease, conditionOnRelated }]
  })
}

interface ChangePlanDetailRow {
  key: string
  nodeId: string
  statusKey?: string
  kind?: ChangeActionKind | 'retire' | 'recycle_file'
  category?: ChangePresentationKind | 'mod' | 'map' | 'file'
  label?: string
  member?: ReturnType<typeof namedPlugin>
  mapName?: string
  memberOnly?: boolean
  bundled?: boolean
  bundledParentId?: string
  retired?: string
  paths?: readonly string[]
  remainsDisabled?: boolean
  fileConflictWith?: string
  bundleReason?: 'enabled' | 'disabled' | 'included'
  selected?: boolean
  reason?: string
  reasons?: ReturnType<typeof describeReasons>
  causes?: string[]
  version?: ReturnType<typeof versionPair>
  preparationStage?: ChangePreparationItem['stage']
  waitsForPackage?: boolean
  diagnostic?: {
    start?: boolean
    path?: string
    depth?: number
    edge?: { step: DeepReadonly<DiagnosticStep>; ownerLabel?: string }
    terminal?: DeepReadonly<DiagnosticStep>
    providers?: { label: string; version?: string | null; enabled: boolean }[]
  }
}

function nodeCategory(node?: DeepReadonly<ChangeNode>): ChangePlanDetailRow['category'] {
  return node?.presentation_kind ?? (node?.kind === 'map' || node?.kind === 'mod' ? node.kind : undefined)
}

function memberCategory(member?: DeepReadonly<NonNullable<ChangeNode['members']>[number]>): ChangePlanDetailRow['category'] {
  if (member?.role === 'dependency') return 'dependency'
  if (member?.role === 'mod' || member?.guid?.trim()) return 'plugin'
}

type FailureStep = DeepReadonly<DiagnosticStep>
interface DiagnosticBranch {
  step: FailureStep
  terminal: boolean
  children: Map<string, DiagnosticBranch>
}

function diagnosticEdgeKey({ owner_id, owner_version, relation, targets, state, reason }: FailureStep) {
  return JSON.stringify([owner_id, owner_version ?? null, state, reason,
    relation ? [relation.kind, relationTarget(relation), relationTargetKey(relation), relation.version,
      relation.prerelease, relation.optional, relation.location, relation.hash] : null,
    targets.map(({ node_id, version, enabled }) => [node_id, version ?? null, enabled]),
  ])
}

function diagnosticDetails(plan: DeepReadonly<ChangePlan>, nodes: ReadonlyMap<string, DeepReadonly<ChangeNode>>, { nodes: labels, dependency }: ReturnType<typeof changePlanLabels>) {
  const starts = new Map<string, { step: FailureStep; children: Map<string, DiagnosticBranch> }>()
  let witness = 0
  for (const blocker of plan.blockers) {
    for (const trace of blocker.traces ?? []) {
      const first = trace[0]
      if (!first) continue
      const key = JSON.stringify([first.owner_id, first.owner_version ?? null])
      let start = starts.get(key)
      if (!start) starts.set(key, start = { step: first, children: new Map() })
      let siblings = start.children
      trace.forEach((step, index) => {
        const terminal = index === trace.length - 1
        // Merge evidence only inside the same prefix. A terminal witness must
        // still get its own cross, even if another witness continues here.
        const edgeKey = terminal ? `terminal:${witness}` : diagnosticEdgeKey(step)
        let branch = siblings.get(edgeKey)
        if (!branch) siblings.set(edgeKey, branch = { step, terminal, children: new Map() })
        siblings = branch.children
      })
      witness++
    }
  }

  const selected = new Set<DeepReadonly<ChangePlan['roots'][number]>>()
  const diagnosticRows: ChangePlanDetailRow[] = []
  function appendBranches(children: Map<string, DiagnosticBranch>, parentKey: string, path: string, depth: number) {
    let position = 0
    for (const branch of children.values()) {
      const { step } = branch
      const terminal = branch.terminal ? step : undefined
      const key = `${parentKey}:${++position}`
      const branchPath = children.size > 1 ? `${path}.${position}` : path
      const diagnostic = { depth, path: children.size > 1 ? branchPath : undefined, terminal }
      if (!step.relation) {
        diagnosticRows.push({ key, nodeId: step.owner_id, label: labels.get(step.owner_id), category: nodeCategory(nodes.get(step.owner_id)),
          version: versionPair(undefined, step.owner_version), diagnostic })
      } else {
        const target = relationTargetValue(step.relation)
        const dependencyLabel = relationTarget(step.relation) === 'guid' ? dependency(target) : target
        const providers = step.targets.map(target => ({ label: labels.get(target.node_id) ?? dependencyLabel, version: target.version, enabled: target.enabled }))
        const only = providers.length === 1 ? providers[0] : undefined
        diagnosticRows.push({ key, nodeId: only ? step.targets[0]!.node_id : step.owner_id, label: only?.label ?? dependencyLabel,
          category: only ? nodeCategory(nodes.get(step.targets[0]!.node_id)) : undefined,
          version: versionPair(undefined, only?.version), diagnostic: { ...diagnostic, edge: { step, ownerLabel: labels.get(step.owner_id) }, providers } })
      }
      appendBranches(branch.children, key, branchPath, depth + 1)
    }
  }

  let startNumber = 0
  for (const { step: first, children } of starts.values()) {
    const matchingRoots = plan.roots.filter(root => root.node_id === first.owner_id)
    const ownerVersion = first.owner_version || matchingRoots[0]?.tag
    // The exact Release can declare a different DLL version. Keep its selected
    // tag visible as a separate row when no evaluated start has that version.
    const coveredRoots = matchingRoots.filter(root => !root.tag || root.tag === ownerVersion)
    coveredRoots.forEach(root => selected.add(root))
    const path = String(++startNumber)
    const key = `path:${path}`
    const standalone = children.size === 1 && !first.relation && [...children.values()][0]?.terminal
    diagnosticRows.push({ key, nodeId: first.owner_id, label: labels.get(first.owner_id), category: nodeCategory(nodes.get(first.owner_id)), selected: !!coveredRoots.length,
      version: versionPair(undefined, ownerVersion), diagnostic: { start: true, path, terminal: standalone ? first : undefined } })
    if (!standalone) appendBranches(children, key, path, 1)
  }
  const roots: ChangePlanDetailRow[] = plan.roots.flatMap((root, index) => selected.has(root) ? [] : ({
    key: `selected:${index}`, nodeId: root.node_id, label: labels.get(root.node_id), category: nodeCategory(nodes.get(root.node_id)),
    version: versionPair(undefined, root.tag), selected: true,
  }))
  return { rows: [...roots, ...diagnosticRows] }
}

/** Keep the order of package actions, or, for a blocked plan, explain the tried paths instead of showing proposed work. */
export function changePlanDetails(plan: DeepReadonly<ChangePlan>, progress?: DeepReadonly<ChangePreparationProgress> | null,
  names = changePlanLabels(plan, progress)) {
  const labels = names.nodes
  const nodes = new Map(plan.nodes.map(node => [node.node_id, node]))
  if (plan.status !== 'ready') return diagnosticDetails(plan, nodes, names)
  const items = new Map(progress?.items.map(item => [item.node_id, item]))
  const actions = progress && (progress.bundled_dlls || progress.actions.length) ? progress.actions : plan.actions
  const coveredNodes = new Set<string>()
  const coveredTags = new Map<string, string>()
  const parentActions = new Map<string, DeepReadonly<ChangeAction>>()
  const memberActions = new Map<string, DeepReadonly<ChangeAction>[]>()
  for (const action of actions) {
    const { node_id: nodeId, member_key: memberKey } = action
    if (memberKey) {
      const group = memberActions.get(nodeId)
      if (group) group.push(action)
      else memberActions.set(nodeId, [action])
    } else if (!parentActions.has(nodeId) || isPackageAction(action)) parentActions.set(nodeId, action)
  }
  const showsRetirementPaths = (id: string) => plan.prepared && !!plan.retired_mod_copies?.[id]?.length
  const actionRow = (action: DeepReadonly<ChangeAction>, bundled = false): ChangePlanDetailRow => {
    const { node_id: nodeId, member_key: memberKey, kind } = action
    const item = items.get(nodeId)
    const changesVersion = isPackageAction(action)
    // A switch may carry a version in the DTO, but it leaves that version installed.
    const version = changesVersion ? versionPair(action.from_tag, item?.tag || action.to_tag) : undefined
    const node = nodes.get(nodeId)
    const member = memberKey ? node?.members?.find(member => member.key === memberKey) : undefined
    const statusKey = changeStatusKey(nodeId, memberKey)
    const plugin = memberKey ? (member ? namedPlugin(member.dll_file) : undefined) ?? namedPlugin(memberKey) : undefined
    const reasons = describeReasons(action.reason_details ?? [], nodeId, names)
    const causes = reasons.length ? [] : relatedLabels(action.caused_by, nodeId, labels)
    coveredNodes.add(nodeId)
    if (version?.to) coveredTags.set(nodeId, version.to)
    const category = memberKey && (node?.kind === 'map' || node?.presentation_kind === 'mod_package') ? memberCategory(member) : nodeCategory(node)
    const path = !bundled && changesVersion && showsRetirementPaths(nodeId) && node?.kind === 'mod' && node.members?.length === 1
      ? node.members[0]?.dll_file : undefined
    return { key: JSON.stringify([nodeId, kind, memberKey ?? null]), nodeId, statusKey, kind, category, label: labels.get(nodeId),
      member: plugin, memberOnly: !!memberKey, paths: path ? [path] : undefined, bundled, bundledParentId: bundled ? nodeId : undefined, reason: action.reason, reasons, causes, version,
      remainsDisabled: !memberKey && changesVersion && node?.kind === 'map' && node.enabled === false,
      preparationStage: changesVersion ? item?.stage : undefined, waitsForPackage: changesVersion }
  }
  const rows: ChangePlanDetailRow[] = []
  const bundledByNode = new Map<string, { member: DeepReadonly<BundledDllDisplay>; action: DeepReadonly<ChangeAction> }[]>()
  const groupedActions = new Set<DeepReadonly<ChangeAction>>()
  const shownRetirements = new Set<string>()
  const appendRetired = (action: DeepReadonly<ChangeAction>) => {
    const { node_id: nodeId } = action
    const copies = plan.retired_mod_copies?.[nodeId]
    if (!copies?.length || !isPackageAction(action) || shownRetirements.has(nodeId)) return
    shownRetirements.add(nodeId)
    const map = nodes.get(nodeId)?.kind === 'map'
    for (const copy of copies) {
      const statusKey = changeStatusKey(nodeId, copy.member_key)
      rows.push({ key: `retire:${statusKey}`, nodeId, statusKey, kind: copy.recycle ? 'recycle_file' : 'retire', category: 'mod', retired: copy.member_key,
        label: (!map && labels.get(nodeId)) || copy.label.trim() || namedPlugin(copy.dll_file)?.name,
        fileConflictWith: map ? labels.get(nodeId) : undefined,
        paths: [copy.dll_file, ...(copy.resource_files ?? [])], version: versionPair(undefined, copy.version) })
    }
  }
  for (const [parentId, bundled] of Object.entries(progress?.bundled_dlls ?? plan.bundled_dlls ?? {})) {
    for (const member of bundled) {
      const action = actions.find(action => action.node_id === member.node_id
        && (action.member_key ?? null) === (member.status_member_key ?? null)
        && action.kind === member.action_kind
        && (action.to_candidate_id ?? null) === (member.candidate_id ?? null))
      if (!action) continue
      const group = bundledByNode.get(parentId)
      if (group) group.push({ member, action })
      else bundledByNode.set(parentId, [{ member, action }])
      if (member.node_id !== parentId || action.member_key) groupedActions.add(action)
    }
  }
  const appendBundled = (parentId: string) => {
    const entries = bundledByNode.get(parentId) ?? []
    for (const { member: bundled, action: sourceAction } of entries) {
      const child = actionRow(sourceAction, true)
      const file = namedPlugin(bundled.dll_file)
      rows.push({ ...child, key: JSON.stringify([parentId, child.key, bundled.member_key]), member: file,
        paths: showsRetirementPaths(parentId) || showsRetirementPaths(sourceAction.node_id) ? [bundled.dll_file] : undefined,
        bundledParentId: parentId,
        category: bundled.role === 'dependency' ? 'dependency' : bundled.role ? 'plugin' : undefined,
        bundleReason: isPackageAction(sourceAction) ? 'included' : sourceAction.kind === 'enable' ? 'enabled' : 'disabled',
        kind: bundled.kind, version: bundled.from_version || bundled.to_version
          ? versionPair(bundled.from_version, bundled.to_version) : undefined,
        mapName: bundled.map_name && mapBundleLabel(bundled.map_name, names.locale),
      })
    }
    for (const { action } of entries) appendRetired(action)
  }
  for (const action of actions) {
    const { node_id: nodeId, member_key: memberKey } = action
    if (groupedActions.has(action)) continue
    const parent = parentActions.get(nodeId)
    if (memberKey && parent) continue
    const row = actionRow(action)
    rows.push(row)
    if (action !== parent) continue

    appendBundled(nodeId)
    appendRetired(action)

    for (const memberAction of memberActions.get(nodeId) ?? []) {
      if (!groupedActions.has(memberAction)) rows.push(actionRow(memberAction, true))
    }
  }
  for (const [parentId, bundled] of bundledByNode) {
    if (!bundled.length || rows.some(row => row.nodeId === parentId && !row.bundled)) continue
    const parent = nodes.get(parentId)
    if (parent) {
      coveredNodes.add(parentId)
      rows.push({ key: `bundled-parent:${parentId}`, nodeId: parentId, label: labels.get(parentId), category: nodeCategory(parent) })
    }
    appendBundled(parentId)
  }
  for (const [nodeId, item] of items) {
    if (!coveredNodes.has(nodeId)) rows.push({ key: `pending:${nodeId}`, nodeId, label: labels.get(nodeId), category: nodeCategory(nodes.get(nodeId)),
      version: versionPair(undefined, item.tag), preparationStage: item.stage })
  }
  for (const root of plan.roots) {
    const nodeId = root.node_id
    if (!labels.has(nodeId) || (coveredNodes.has(nodeId) && (!root.tag || root.tag === coveredTags.get(nodeId)))
      || (!coveredNodes.has(nodeId) && items.has(nodeId) && (!root.tag || root.tag === items.get(nodeId)?.tag))) continue
    rows.push({ key: `selected:${nodeId}`, nodeId, label: labels.get(nodeId), category: nodeCategory(nodes.get(nodeId)), version: versionPair(undefined, root.tag), selected: true })
  }
  for (const { node_id, path } of plan.file_conflict_removals ?? []) {
    const statusKey = changeStatusKey(node_id, path)
    rows.push({ key: `file:${statusKey}`, nodeId: node_id, statusKey, kind: 'recycle_file',
      category: 'file', label: path, fileConflictWith: labels.get(node_id) })
  }
  return { rows }
}

/** This measures verified packages, never pretends to measure solver progress. */
export function preparationCompletion(progress: DeepReadonly<ChangePreparationProgress> | null | undefined) {
  const packages = new Set(progress?.actions.filter(isPackageAction).map(action => action.node_id))
  const items = progress?.items.filter(item => packages.has(item.node_id)) ?? []
  const total = items.length
  const completed = items.filter(item => item.stage === 'ready').length
  return { completed, total, percentage: total ? Math.floor(completed / total * 100) : null }
}

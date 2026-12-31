import { computed, onBeforeUnmount, shallowRef, watch } from 'vue'
import { api, watchDiyChefFiles } from '../services/tauri'
import { useDashboard } from './useDashboardStore'
import { useNotify } from '../useNotify'
import { t } from '../i18n'
import { backendMessageOf } from '../locale/backend'
import { ignoredLegacyTargets, legacyTargetSignature } from '../diychef/migration'
import type { ChefChange, ChefEditorOpen, ChefEditorSnapshot, ChefValidation, HatReference, ChefFilesChanged } from '../diychef/types'
import {
  changeChefHat, changeResourcePrivacy, copyEditState, createChefDraft, draftSignature, moveChef, type ChefPrivacyKind,
  rebaseInitializedDraft, removeProblemRow, resetChefDraft, setDefaultChef, toggleChef, placeChef, disableChefs, enableAllChefs, disableAllChefs,
  type ChefEditResult, type ChefEditState,
} from '../diychef/draft'

interface EditorOptions {
  confirmChanges: (changes: ChefChange[]) => Promise<boolean>
  cancelChanges: () => void
  demoSnapshot?: () => ChefEditorSnapshot | null
  confirmMigration?: () => Promise<boolean>
  interactionBusy?: () => boolean
}

// Reads register one backend watcher, so their order must survive page unmounts.
let editorReadBarrier: Promise<void> = Promise.resolve()
function queueEditorRead(scanGeneration: number, targetId: string | undefined, isCurrent: () => boolean): Promise<ChefEditorOpen | null> {
  const read = editorReadBarrier.then(() => isCurrent() ? api.diyChefOpen(scanGeneration, targetId) : null)
  // A failed or cancelled read must still release the next editor's request.
  editorReadBarrier = read.then(() => {}, () => {})
  return read
}

/** Disk snapshots and editable state are independent until a successful write and read-back. */
export function useDiyChefEditor(options: EditorOptions) {
  const dashboard = useDashboard()
  const notify = useNotify()
  const snapshot = shallowRef<ChefEditorSnapshot | null>(null)
  const state = shallowRef<ChefEditState | null>(null)
  const opened = shallowRef<ChefEditorOpen | null>(null)
  const loading = shallowRef(false)
  const saving = shallowRef(false)
  const initializing = shallowRef(false)
  const migrating = shallowRef(false)
  const ignoredMigration = shallowRef('')
  const operationError = shallowRef('')
  const validationError = shallowRef('')
  const error = computed(() => operationError.value || validationError.value)
  const needsReload = shallowRef(false)
  const pendingFiles = shallowRef<ChefFilesChanged | null>(null)
  const checkingFiles = shallowRef(false)
  const validation = shallowRef<ChefValidation | null>(null)
  const undoState = shallowRef<ChefEditState | null>(null)
  const demonstrating = computed(() => !!options.demoSnapshot?.())
  const gameRunning = computed(() => !demonstrating.value && (dashboard.game.value?.kitchen_running ?? false))
  const saveBlockedByGame = computed(() => gameRunning.value && snapshot.value?.target.supports_live_save !== true)
  const readOnly = computed(() => snapshot.value?.target.compatibility === 'read_only')
  const stale = computed(() => !demonstrating.value && !!snapshot.value && dashboard.modsGeneration.value !== snapshot.value.target.generation)
  const busy = computed(() => loading.value || saving.value || initializing.value || migrating.value)
  const editable = computed(() => !!state.value && !busy.value && !readOnly.value)
  const baselineSignature = computed(() => snapshot.value ? draftSignature(createChefDraft(snapshot.value)) : '')
  const dirty = computed(() => !demonstrating.value && !!state.value && draftSignature(state.value.draft) !== baselineSignature.value)
  const canSave = computed(() => dirty.value && !busy.value && !readOnly.value && !saveBlockedByGame.value && !stale.value && !needsReload.value && !pendingFiles.value && !checkingFiles.value && snapshot.value?.source.state === 'present')
  const diagnostics = computed(() => validation.value?.diagnostics ?? snapshot.value?.diagnostics ?? [])
  const legacyTargets = computed(() => opened.value?.legacy_targets ?? [])
  const migrationSignature = computed(() => legacyTargetSignature(legacyTargets.value, dashboard.config.value?.game.path ?? ''))
  const migrationVisible = computed(() => !demonstrating.value && legacyTargets.value.length > 0
    && ignoredMigration.value !== migrationSignature.value && !ignoredLegacyTargets.has(migrationSignature.value))
  const canMigrate = computed(() => migrationVisible.value && opened.value?.migration_available === true
    && !!snapshot.value && !busy.value && !gameRunning.value && !stale.value && !needsReload.value && !pendingFiles.value && !checkingFiles.value)
  let generation = 0
  let validationGeneration = 0
  let validationTimer: ReturnType<typeof setTimeout> | null = null
  let disposed = false
  let unlistenFiles: (() => void) | null = null
  let filesListening: Promise<void> | null = null
  let filesListenerEpoch = 0
  let filesListeningEnabled = true
  let deferredMissingInitialization = false
  const pendingDiskOperations = new Set<symbol>()
  let suspended: ReturnType<typeof captureEditor> | null = null

  function sameTarget(changed: ChefFilesChanged, current: ChefEditorSnapshot | null) {
    return !!current && changed.target_id === current.target.id && changed.generation === current.target.generation
  }

  function stopFilesListening() {
    filesListeningEnabled = false
    filesListenerEpoch += 1
    unlistenFiles?.()
    unlistenFiles = null
  }

  async function ensureFilesListening() {
    if (disposed) return
    filesListeningEnabled = true
    if (unlistenFiles || filesListening) {
      await filesListening
      return
    }
    const epoch = ++filesListenerEpoch
    const listening = watchDiyChefFiles(changed => {
      if (filesListeningEnabled && filesListenerEpoch === epoch) filesChanged(changed)
    }).then(stop => {
      if (disposed || !filesListeningEnabled || filesListenerEpoch !== epoch) stop()
      else unlistenFiles = stop
    }).catch(() => { /* Watching is optional; explicit reload remains available. */ })
    filesListening = listening
    await listening
    if (filesListening === listening) filesListening = null
  }

  function filesChanged(changed: ChefFilesChanged) {
    if (disposed || !filesListeningEnabled) return
    // During an explicit open, the new backend watch may fire before the new
    // snapshot arrives. Keep its notification until that read finishes.
    const current = demonstrating.value ? suspended?.snapshot ?? null : snapshot.value
    if (!loading.value && !sameTarget(changed, current)) return
    const previous = pendingFiles.value
    pendingFiles.value = { ...changed, resources_changed: changed.resources_changed
      || !!previous && previous.target_id === changed.target_id && previous.generation === changed.generation && previous.resources_changed }
  }

  async function readExternalFiles() {
    if (disposed || demonstrating.value || busy.value || checkingFiles.value || options.interactionBusy?.() || stale.value) return
    const changed = pendingFiles.value
    const current = snapshot.value
    if (!changed) return
    pendingFiles.value = null
    if (!sameTarget(changed, current) || !current) return
    const ticket = generation
    checkingFiles.value = true
    try {
      // External deletion never starts initialization; only an initial open's
      // deferred initialization may resume after these file reads settle.
      const result = await queueEditorRead(current.target.generation, current.target.id,
        () => !disposed && ticket === generation && !demonstrating.value && snapshot.value === current && !stale.value)
      if (disposed) return
      if (!result || ticket !== generation || demonstrating.value || snapshot.value !== current || stale.value) {
        // A tutorial can both start and finish during this read; retain its event for the restored target.
        const restored = demonstrating.value ? suspended?.snapshot ?? null : snapshot.value
        if (sameTarget(changed, restored)) filesChanged(changed)
        return
      }
      if (!result.snapshot || !sameTarget(changed, result.snapshot)) { reportOperationFailure('diychef.targetChanged'); return }
      if (!changed.resources_changed && result.snapshot.source.revision === current.source.revision
        && result.snapshot.catalog_revision === current.catalog_revision) return
      // Recheck the latest draft after IPC: typing while a read was in flight
      // must preserve that edit and its undo history as well.
      if (dirty.value) { reportOperationFailure('diychef.conflict'); return }
      if (options.interactionBusy?.()) { filesChanged(changed); return }
      opened.value = result
      acceptSnapshot(result.snapshot)
    } catch (reason) {
      if (!disposed && ticket === generation) {
        needsReload.value = true
        reportOperationFailure(reason)
      }
    } finally {
      checkingFiles.value = false
      if (deferredMissingInitialization && !dirty.value && !options.interactionBusy?.()) void initializeMissing()
    }
  }

  function captureEditor() {
    return {
      snapshot: snapshot.value, state: state.value, opened: opened.value, undo: undoState.value,
      validation: validation.value, operationError: operationError.value, validationError: validationError.value,
      needsReload: needsReload.value, diskWasPending: pendingDiskOperations.size > 0,
    }
  }

  function invalidateRequests() {
    generation += 1
    validationGeneration += 1
    if (validationTimer) clearTimeout(validationTimer)
    validationTimer = null
    options.cancelChanges()
    loading.value = false
    saving.value = false
    initializing.value = false
    migrating.value = false
  }

  function acceptSnapshot(value: ChefEditorSnapshot, preserveDraft = false) {
    const previous = state.value
    const wasDirty = dirty.value
    snapshot.value = value
    state.value = preserveDraft && wasDirty && previous
      ? rebaseInitializedDraft(previous, value)
      : { draft: createChefDraft(value) }
    if (preserveDraft && undoState.value) undoState.value = rebaseInitializedDraft(undoState.value, value)
    else undoState.value = null
    validation.value = null
    operationError.value = ''
    validationError.value = ''
    needsReload.value = false
  }

  function applySnapshot(value: ChefEditorSnapshot, expectedSessionId: string, expectedTargetId: string) {
    const current = snapshot.value
    if (!current || current.session_id !== expectedSessionId || current.target.id !== expectedTargetId
      || value.session_id !== expectedSessionId || value.target.id !== expectedTargetId
      || value.target.generation !== current.target.generation) return false
    acceptSnapshot(value)
    if (opened.value?.snapshot) opened.value = { ...opened.value, snapshot: value }
    pendingFiles.value = null
    return true
  }

  function reportOperationFailure(reason: unknown) {
    const raw = reason instanceof Error ? reason.message : String(reason)
    // Match the raw IPC tag before translation; a written file or stale revision
    // must be re-read before another save can use the old baseline credentials.
    const tag = raw.split('?', 1)[0]
    if (['diychef.conflict', 'diychef.writtenReadFailed', 'diychef.targetChanged', 'diychef.sessionExpired', 'diychef.staleScan'].includes(tag!)) needsReload.value = true
    operationError.value = backendMessageOf(reason)
  }

  async function initializeMissing() {
    if (disposed || demonstrating.value) return
    const current = snapshot.value
    if (!current || current.source.state !== 'missing') { deferredMissingInitialization = false; return }
    if (needsReload.value || stale.value || saveBlockedByGame.value || readOnly.value || busy.value || error.value) return
    if (pendingFiles.value || checkingFiles.value) { deferredMissingInitialization = true; return }
    deferredMissingInitialization = false
    const ticket = generation
    const operation = Symbol()
    pendingDiskOperations.add(operation)
    initializing.value = true
    try {
      const result = await api.diyChefInitialize(current.session_id, current.source.revision)
      if (!disposed && ticket === generation) acceptSnapshot(result, true)
    } catch (reason) {
      if (!disposed && ticket === generation) reportOperationFailure(reason)
    } finally {
      pendingDiskOperations.delete(operation)
      if (!disposed && ticket === generation) {
        initializing.value = false
        scheduleValidation()
      }
    }
  }

  async function open(targetId?: string, rescan = false): Promise<void> {
    if (disposed || demonstrating.value || busy.value) return
    deferredMissingInitialization = false
    const ticket = ++generation
    validationGeneration += 1
    loading.value = true
    operationError.value = ''
    validationError.value = ''
    try {
      await ensureFilesListening()
      if (disposed || ticket !== generation) return
      await dashboard.ensureLoaded()
      if (disposed || ticket !== generation) return
      if (rescan) await dashboard.loadLocalMods()
      if (disposed || ticket !== generation) return
      await dashboard.ensureLocalModsLoaded()
      if (disposed || ticket !== generation) return
      const result = await queueEditorRead(dashboard.modsGeneration.value, targetId,
        () => !disposed && ticket === generation && !demonstrating.value)
      if (!result || disposed || ticket !== generation) return
      opened.value = result
      if (result.status === 'version_blocked') {
        stopFilesListening()
        snapshot.value = null
        state.value = null
        undoState.value = null
        pendingFiles.value = null
        return
      }
      if (result.snapshot) acceptSnapshot(result.snapshot)
      else { snapshot.value = null; state.value = null; undoState.value = null }
    } catch (reason) {
      if (!disposed && ticket === generation) reportOperationFailure(reason)
    } finally {
      if (!disposed && ticket === generation) {
        loading.value = false
        await initializeMissing()
      }
    }
  }

  async function validateCurrent() {
    const current = snapshot.value
    const edit = state.value
    if (disposed || demonstrating.value || !current || !edit || busy.value || readOnly.value || stale.value) return
    const ticket = ++validationGeneration
    try {
      const result = await api.diyChefValidate(current.session_id, edit.draft)
      if (!disposed && ticket === validationGeneration && edit === state.value) {
        validation.value = result
        validationError.value = ''
      }
    } catch (reason) {
      if (!disposed && ticket === validationGeneration && edit === state.value) validationError.value = backendMessageOf(reason)
    }
  }

  function ignoreMigration() {
    if (busy.value) return
    ignoredMigration.value = migrationSignature.value
    ignoredLegacyTargets.add(migrationSignature.value)
  }

  async function migrate() {
    if (disposed || !canMigrate.value || !snapshot.value) return
    const ticket = generation
    if (options.confirmMigration && !await options.confirmMigration()) return
    if (disposed || ticket !== generation || !canMigrate.value || !snapshot.value) return
    const current = snapshot.value
    const operation = Symbol()
    pendingDiskOperations.add(operation)
    migrating.value = true
    let failure: unknown = null
    try { await api.diyChefMigrate(current.target.generation, current.target.id) }
    catch (reason) { failure = reason }
    finally {
      pendingDiskOperations.delete(operation)
      if (!disposed && ticket === generation) {
        migrating.value = false
        // The command can invalidate the generation on either outcome. A fresh
        // scan also updates the page if another installation changed meanwhile.
        await open(current.target.id, true)
        if (failure !== null) reportOperationFailure(failure)
        else notify.success(t('diychef.migrationDone'))
      }
    }
  }

  function scheduleValidation() {
    if (disposed || demonstrating.value) return
    validationGeneration += 1
    if (validationTimer) clearTimeout(validationTimer)
    validationTimer = setTimeout(() => { validationTimer = null; void validateCurrent() }, 280)
  }

  function edit(next: ChefEditState) {
    if (!editable.value || !state.value || next === state.value) return
    undoState.value = copyEditState(state.value)
    state.value = next
    validation.value = null
    validationError.value = ''
    scheduleValidation()
  }

  function applyResult(result: ChefEditResult) {
    if (result.error) notify.info(t(`diychef.${result.error}`))
    else if (result.state) {
      edit(result.state)
      if (result.notice) notify.info(t(`diychef.${result.notice}`))
    }
  }

  function toggle(chefId: string) {
    if (editable.value && snapshot.value && state.value) applyResult(toggleChef(state.value, snapshot.value, chefId))
  }
  function setDefault(chefId: string) {
    if (editable.value && snapshot.value && state.value) applyResult(setDefaultChef(state.value, snapshot.value, chefId))
  }
  function move(chefId: string, targetChefId: string) {
    if (state.value && snapshot.value) edit(moveChef(state.value, snapshot.value, chefId, targetChefId))
  }
  function place(chefIds: string | readonly string[], targetChefId: string | null, after: boolean) {
    if (editable.value && state.value && snapshot.value) applyResult(placeChef(state.value, snapshot.value, chefIds, targetChefId, after))
  }
  function disable(chefIds: readonly string[]) {
    if (editable.value && state.value && snapshot.value) applyResult(disableChefs(state.value, snapshot.value, chefIds))
  }
  function enableAll() {
    if (editable.value && state.value && snapshot.value) applyResult(enableAllChefs(state.value, snapshot.value))
  }
  function disableAll() {
    if (editable.value && state.value && snapshot.value) applyResult(disableAllChefs(state.value, snapshot.value))
  }
  function changeHat(chefIds: string | readonly string[], hat: HatReference | null, privacy: ReadonlyMap<string, boolean> = new Map()) {
    if (!state.value || !snapshot.value) return
    const next = changeResourcePrivacy(state.value, snapshot.value, 'hat', privacy)
    edit(hat ? changeChefHat(next, chefIds, hat) : next)
  }
  function togglePrivacy(kind: ChefPrivacyKind, id: string, makePrivate: boolean) {
    if (state.value && snapshot.value) edit(changeResourcePrivacy(state.value, snapshot.value, kind, new Map([[id, makePrivate]])))
  }
  function setLobby(value: boolean) {
    if (!state.value) return
    const next = copyEditState(state.value)
    next.draft.lobby_switch = value
    next.draft.acknowledged_change_ids = []
    edit(next)
  }
  function removeProblem(rowId: string) {
    if (state.value && snapshot.value) applyResult(removeProblemRow(state.value, snapshot.value, rowId))
  }
  function reset(mode: 'keep_black_cat' | 'restore_default') {
    if (!state.value || !snapshot.value || !editable.value) return
    try { edit(resetChefDraft(state.value, snapshot.value, mode)) }
    catch (reason) { notify.error(backendMessageOf(reason)) }
  }
  function undo() {
    if (!editable.value || !undoState.value) return
    state.value = undoState.value
    undoState.value = null
    validation.value = null
    scheduleValidation()
  }

  async function save(): Promise<boolean> {
    if (disposed || demonstrating.value) return false
    if (!canSave.value || !snapshot.value || !state.value) return !dirty.value
    const current = snapshot.value
    const pending = copyEditState(state.value)
    const ticket = generation
    const operation = Symbol()
    saving.value = true
    operationError.value = ''
    validationError.value = ''
    validationGeneration += 1
    try {
      const checked = await api.diyChefValidate(current.session_id, pending.draft)
      if (disposed || demonstrating.value || ticket !== generation || saveBlockedByGame.value) return false
      validation.value = checked
      if (checked.save_blocking) { notify.error(t('diychef.validationBlocked')); return false }
      if (checked.changes.length && !await options.confirmChanges(checked.changes)) return false
      if (disposed || demonstrating.value || ticket !== generation || saveBlockedByGame.value) return false
      pending.draft.acknowledged_change_ids = checked.changes.map((change) => change.id)
      pendingDiskOperations.add(operation)
      const result = await api.diyChefSave(current.session_id, pending.draft)
      if (disposed || ticket !== generation) return false
      acceptSnapshot(result)
      notify.success(t(result.target.supports_live_save === true ? 'diychef.savedLive' : 'diychef.saved'))
      return true
    } catch (reason) {
      if (!disposed && ticket === generation) reportOperationFailure(reason)
      return false
    } finally {
      pendingDiskOperations.delete(operation)
      if (!disposed && ticket === generation) saving.value = false
    }
  }

  watch(() => options.demoSnapshot?.() ?? null, (demo) => {
    if (disposed) return
    if (demo) {
      suspended ??= captureEditor()
      invalidateRequests()
      opened.value = { status: 'ready', candidates: [], snapshot: demo }
      acceptSnapshot(demo)
    } else if (suspended) {
      const real = suspended
      suspended = null
      invalidateRequests()
      snapshot.value = real.snapshot
      state.value = real.state
      opened.value = real.opened
      undoState.value = real.undo
      validation.value = real.validation
      operationError.value = real.operationError
      validationError.value = real.validationError
      needsReload.value = real.needsReload
      // A write already sent before the tutorial cannot be cancelled. Retain its
      // draft, but require a fresh baseline rather than reuse old revision tokens.
      if (real.diskWasPending) reportOperationFailure('diychef.conflict')
      if (!real.opened) void open()
      else if (!real.diskWasPending) { void initializeMissing(); if (dirty.value) scheduleValidation() }
    }
  }, { immediate: true, flush: 'sync' })
  watch(gameRunning, (running) => { if (!running) void initializeMissing() })
  // Read page interaction state only when an event exists; setup has not yet
  // constructed the drag/selection controllers when this composable is created.
  watch([pendingFiles, checkingFiles, busy, demonstrating, stale,
    () => !!pendingFiles.value && (options.interactionBusy?.() ?? false)], () => { void readExternalFiles() })
  onBeforeUnmount(() => {
    disposed = true
    generation += 1
    validationGeneration += 1
    if (validationTimer) clearTimeout(validationTimer)
    stopFilesListening()
    options.cancelChanges()
  })
  return {
    snapshot, state, opened, loading, saving, initializing, migrating, error, validation, diagnostics, needsReload, pendingFiles,
    gameRunning, saveBlockedByGame, readOnly, stale, busy, editable, dirty, canSave, demonstrating,
    legacyTargets, migrationVisible, canMigrate, ignoreMigration, migrate,
    canUndo: computed(() => !!undoState.value && editable.value),
    open, save, applySnapshot, reportOperationFailure, toggle, setDefault, move, place, disable, enableAll, disableAll, changeHat, togglePrivacy, setLobby, removeProblem, reset, undo,
  }
}

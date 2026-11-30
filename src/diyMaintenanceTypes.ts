import type { ChangeExecutionStage, ChangePreparationItem } from './modChanges/types'

export interface DiyMaintenancePreview {
  game_directory: string
  plugins_directory: string
  diy_level: {
    dll_path: string
    version: string | null
    savefiles_path: string | null
    levels_path: string | null
  } | null
  game_running: boolean
  revision: string
  repair_packages: ChangePreparationItem[] | null
}

export interface DiyRepairRequest {
  revision: string
  skip_missing_savefiles: boolean
  skip_missing_levels: boolean
}

export type DiyRepairStep = 'backup' | 'download' | 'prepare' | 'remove' | 'install' | 'saves' | 'levels' | 'finalize'

export interface DiyRepairAmount {
  completed: number
  total: number
  unit: 'bytes' | 'items'
}

export type DiyRepairActivity =
  | { step: 'prepare'; phase: 'stage_packages' | 'restore_data' | 'prepare_transaction' }
  | { step: 'finalize'; phase: 'commit' | 'cleanup' }

export interface DiyRepairProgress {
  steps: Partial<Record<DiyRepairStep, ChangeExecutionStage>>
  amounts: Partial<Record<DiyRepairStep, DiyRepairAmount>>
  packages: ChangePreparationItem[]
  activity?: DiyRepairActivity | null
}

export interface DiyRepairResult {
  ok: boolean
  message: string
  backup_path: string | null
  progress: DiyRepairProgress
}

export interface DiySaveBackupResult {
  backup_path: string
}

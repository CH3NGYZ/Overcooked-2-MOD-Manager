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
}

export interface DiyRepairRequest {
  revision: string
  skip_missing_savefiles: boolean
  skip_missing_levels: boolean
}

export type DiyRepairStage = 'preparing' | 'backing_up' | 'installing' | 'restoring'

export interface DiyRepairResult {
  ok: boolean
  message: string
  backup_path: string | null
}

export interface DiySaveBackupResult {
  backup_path: string
}

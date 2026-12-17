import { request } from './request'

/** Which browser player the dashboard uses for live playback. */
export type PlayerBackend = 'mpegts' | 'jessibuca' | 'auto'

export interface DashboardSettings {
  player: PlayerBackend
}

export function getSettings() {
  return request<DashboardSettings>('/system/settings')
}

export function saveSettings(settings: DashboardSettings) {
  return request<DashboardSettings>('/system/settings', { method: 'POST', body: settings })
}

/** Record-segment retention cleanup policy (applied by a periodic worker). */
export interface CleanupConfig {
  enabled: boolean
  /** Delete segments older than this many days (0 = off). */
  max_age_days: number
  /** Keep total recording size under this many GiB, prune oldest first (0 = off). */
  max_total_gb: number
  min_free_gb: number
  orphan_merge_hours: number
  missing_index_hours: number
  remove_empty_dirs: boolean
  /** How often the worker runs, in minutes. */
  interval_minutes: number
}

export function getCleanup() {
  return request<CleanupConfig>('/system/cleanup')
}

export function saveCleanup(config: CleanupConfig) {
  return request<CleanupConfig>('/system/cleanup', { method: 'POST', body: config })
}

export interface StorageListing {
  root: string | null
  host_root: string | null
  cleanup: boolean
  usage: {
    disk: { available: number; capacity: number }
    records: number
    merges: number
    live: number
    other: number
    total: number
    skipped: number
  } | null
  last_run: {
    finished_at: number
    removed: number
    recovered: number
    directories: number
    stale_indexes: number
    errors: number
  } | null
  entries: {
    name: string
    label: string | null
    segment_id: string | null
    merge_id: string | null
    directory: boolean
    bytes: number
    modified: number
    managed: boolean
  }[]
}

export function getStorage(path: string) {
  return request<StorageListing>(`/system/storage?path=${encodeURIComponent(path)}`)
}

export function getTimeZone() {
  return request<{ timezone: string }>('/system/timezone')
}

export function saveTimeZone(timezone: string) {
  return request<{ timezone: string }>('/system/timezone', { method: 'POST', body: { timezone } })
}

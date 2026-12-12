import type { MapInfo, ModRepository } from './types'

export const RECENT_RELEASE_WINDOW_MS = 7 * 24 * 60 * 60 * 1000
const MAX_HIGHLIGHT_MIX = 16

export interface OnlineVersionTime {
  timestamp: number
  source: 'asset-uploaded' | 'tag-created' | 'mapset-tag' | 'release-published' | 'release-created'
  highlight: boolean
}

function parseTimestamp(value: string | null | undefined): number | null {
  if (!value) return null
  const timestamp = Date.parse(value)
  return Number.isFinite(timestamp) ? timestamp : null
}

export function modVersionTime(repo: ModRepository): OnlineVersionTime | null {
  const release = repo.cached_releases[0]
  if (!release) return null
  const tagTime = parseTimestamp(release.tag_created_at)
  if (tagTime !== null) return { timestamp: tagTime, source: 'tag-created', highlight: true }

  const publishedAt = parseTimestamp(release.release_published_at)
  if (publishedAt !== null) return { timestamp: publishedAt, source: 'release-published', highlight: true }

  const createdAt = parseTimestamp(release.release_created_at)
  if (createdAt !== null) return { timestamp: createdAt, source: 'release-created', highlight: true }
  return null
}

export function mapVersionTime(map: Pick<MapInfo, 'latest_package_uploaded_at' | 'latest_release' | 'cached_releases' | 'latest_tag'>): OnlineVersionTime | null {
  const uploadedAt = map.latest_package_uploaded_at
  if (typeof uploadedAt === 'number' && Number.isFinite(uploadedAt)) {
    return { timestamp: uploadedAt, source: 'asset-uploaded', highlight: true }
  }

  const release = map.latest_release ?? map.cached_releases.find(entry => entry.tag_name === map.latest_tag)
  const tagTime = parseTimestamp(release?.tag_created_at)
  if (tagTime === null) return null
  const shared = !!release?.shared_release_tag
  return { timestamp: tagTime, source: shared ? 'mapset-tag' : 'tag-created', highlight: !shared }
}

export function recentAccentMix(value: OnlineVersionTime | null, now: number): number {
  if (!value || !value.highlight || value.timestamp > now) return 0
  const age = now - value.timestamp
  if (age >= RECENT_RELEASE_WINDOW_MS) return 0
  return Math.round(MAX_HIGHLIGHT_MIX * (1 - age / RECENT_RELEASE_WINDOW_MS) * 100) / 100
}

export function compareVersionTimes(left: OnlineVersionTime | null, right: OnlineVersionTime | null): number {
  if (left === null) return right === null ? 0 : 1
  if (right === null) return -1
  return right.timestamp - left.timestamp
}

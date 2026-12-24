import { t } from './i18n.ts'
import { formatFileSize } from './repositoryAssets.ts'
import type { DownloadProgress, DownloadRaceSource } from './types'

type SourcePresentationPhase = DownloadProgress['phase'] | DownloadRaceSource['phase']

export function downloadPercent({ downloaded, total, phase }: Pick<DownloadProgress, 'downloaded' | 'total'> & { phase?: SourcePresentationPhase }): number | null {
  if (!total || (downloaded === 0 && phase !== 'downloading')) return null
  return Math.min(100, downloaded / total * 100)
}

export function downloadAmount({ downloaded, total }: Pick<DownloadProgress, 'downloaded' | 'total'>): string {
  const amount = downloaded === 0 ? '0 B' : formatFileSize(downloaded)
  return total ? `${amount} / ${formatFileSize(total)}` : t('tools.downloadReceived', { amount })
}

export function downloadRate({ phase, speed_bytes, race }: Pick<DownloadProgress, 'race'> & { phase?: SourcePresentationPhase; speed_bytes: number | null }): string {
  if (phase !== 'downloading') return ''
  const primary = race?.sources.find(source => source.id === race.primary_id)
  const speed = primary ? primary.speed_bytes : speed_bytes
  return speed === null ? t('tools.downloadRace.measuring') : formatTransferRate(speed)
}

export function formatTransferRate(speed: number): string {
  const mib = speed / (1024 * 1024)
  return mib >= 1 ? `${mib.toFixed(1)} MB/s` : `${Math.round(speed / 1024)} KB/s`
}

export function downloadSegments({ segments, downloaded, total }: Pick<DownloadProgress, 'segments' | 'downloaded' | 'total'>) {
  if (!segments?.length || !total || !Number.isSafeInteger(total)) return []
  let offset = 0, received = 0
  const parts = []
  for (const part of segments) {
    const length = part.end - part.start
    if (part.start !== offset || !Number.isSafeInteger(part.end) || part.end > total || length <= 0
      || !Number.isSafeInteger(part.downloaded) || part.downloaded < 0 || part.downloaded > length) return []
    const state = part.active ? 'active' : part.downloaded === length ? 'complete' : 'pending'
    parts.push({ ...part, length, state, left: 100 * part.start / total, width: 100 * length / total, fill: 100 * part.downloaded / length })
    received += part.downloaded
    offset = part.end
  }
  // A route switch or older backend may have no usable interval snapshot.
  return offset === total && received === downloaded ? parts : []
}

export function downloadRoute({ route, route_id }: Pick<DownloadProgress, 'route' | 'route_id'>): string {
  const kind = route === 'proxy' ? t('common.proxy') : route === 'direct' ? t('common.direct') : ''
  return [kind, route_id].filter(Boolean).join(' · ')
}

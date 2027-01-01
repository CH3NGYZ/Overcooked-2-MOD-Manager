import { computed, ref, toValue, watch, type MaybeRefOrGetter } from 'vue'
import { useEvaluationSubject } from '../modChanges/useEvaluationSubject'
import { mapDependencyRows } from '../dependencyRows'
import { pickI18n, t } from '../i18n'
import { mapRelations } from '../levelSetStatus'
import { isPrereleaseVersion, formatVersion } from '../modStatus'
import { matchedReleaseAssets } from '../repositoryAssets'
import type { InstalledMod, MapInfo, ReleaseInfo, ModRepository } from '../types'

interface UseMapReleaseDetailOptions {
  maps: MaybeRefOrGetter<readonly MapInfo[]>
  detailId: MaybeRefOrGetter<string | null>
  mods: MaybeRefOrGetter<readonly InstalledMod[]>
  repositories: MaybeRefOrGetter<readonly ModRepository[]>
  mapName: (map: MapInfo) => string
  isInstalled: (map: MapInfo) => boolean
}

/** Map-specific projection and selection state for the shared Release detail panel. */
export function useMapReleaseDetail(options: UseMapReleaseDetailOptions) {
  const selectedTag = ref<string | null>(null)
  const selectedAssetName = ref<string | null>(null)
  const mapList = () => toValue(options.maps)
  const activeMapId = () => toValue(options.detailId)

  const map = computed(() => mapList().find((entry) => entry.id === activeMapId()) ?? null)
  const releases = computed<ReleaseInfo[]>(() => map.value?.cached_releases ?? [])
  const latestTag = computed(() => releases.value[0]?.tag_name ?? map.value?.latest_tag ?? null)
  const version = computed({
    get: () => selectedTag.value ?? latestTag.value,
    set: (tag: string | null) => { selectedTag.value = tag },
  })
  const release = computed<ReleaseInfo | null>(() =>
    releases.value.find(entry => entry.tag_name === version.value) ?? null,
  )
  const deferAssessment = computed(() => !!map.value && (map.value.pending_catalog_commit || !options.isInstalled(map.value)))
  useEvaluationSubject(() => {
    const tag = release.value?.tag_name
    if (!map.value || map.value.release_history_only || map.value.pending_catalog_commit || !tag) return undefined
    // On uninstalled maps only grouped declarations need peer-conflict facts.
    if (deferAssessment.value && !mapRelations(map.value, tag).some(rule => rule.group)) return undefined
    return { map_id: map.value.id, tag }
  })
  const versions = computed(() => releases.value.map((entry) => ({
    label: formatVersion(entry.tag_name || entry.version || ''),
    value: entry.tag_name,
  })))
  const dependencies = computed(() => map.value?.release_history_only ? [] : mapDependencyRows(map.value, {
    maps: mapList().filter(entry => !entry.release_history_only),
    mods: toValue(options.mods),
    repositories: toValue(options.repositories),
    translate: t,
    pickName: pickI18n,
    version: release.value?.tag_name ?? null,
    deferAssessment: deferAssessment.value,
  }))
  const assets = computed(() => {
    const current = release.value
    if (!current) return []
    if (map.value?.shared_release_notes) return current.assets.slice(0, 1)
    const matched = matchedReleaseAssets(current, map.value?.asset_rules ?? [])
    return matched.length ? matched : current.assets.filter((asset) => !!asset.download_url)
  })
  const asset = computed(() =>
    assets.value.find((entry) => entry.name === selectedAssetName.value)
    ?? assets.value[0]
    ?? null,
  )
  const releaseTag = computed(() => release.value?.tag_name || release.value?.name || '—')
  const prerelease = computed(() =>
    release.value
      ? isPrereleaseVersion(release.value.tag_name || release.value.version, release.value.apiPrerelease, release.value.prerelease)
      : false,
  )
  const note = computed(() =>
    map.value ? pickI18n(map.value.note_i18n, map.value.note ?? '') : '',
  )
  const name = computed(() => (map.value ? options.mapName(map.value) : ''))
  const primaryAction = computed<'install' | 'refresh'>(() =>
    version.value && !map.value?.last_error && !map.value?.release_history_only ? 'install' : 'refresh',
  )

  watch(activeMapId, () => { selectedTag.value = null })
  watch(
    [activeMapId, version],
    () => { selectedAssetName.value = null },
  )

  return {
    detailMap: map,
    detailRelease: release,
    detailVersions: versions,
    detailDependencies: dependencies,
    detailAssets: assets,
    detailAsset: asset,
    detailSelectedTag: version,
    detailSelectedAsset: selectedAssetName,
    detailReleaseTag: releaseTag,
    detailPrerelease: prerelease,
    detailNote: note,
    detailName: name,
    detailPrimaryAction: primaryAction,
  }
}

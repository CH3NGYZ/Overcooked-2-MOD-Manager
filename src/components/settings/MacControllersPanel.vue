<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NButton, NRadioButton, NRadioGroup } from 'naive-ui'
import { GameControllerOutline } from '@vicons/ionicons5'
import { t } from '../../i18n'
import { backendMessageOf, translateBackendMessage } from '../../locale/backend'
import { api, type MacControllerChange, type MacControllerStatus } from '../../services/tauri'
import { useGameOperationGate } from '../../composables/useGameOperationGate'
import { useNotify } from '../../useNotify'
import SettingsGroup from './SettingsGroup.vue'
import SettingsRow from './SettingsRow.vue'

const props = defineProps<{ gamePath: string; frameworkInstalled: boolean; blocked: boolean }>()
const status = ref<MacControllerStatus | null>(null)
const reading = ref(false)
const updating = ref(false)
const error = ref('')
const message = useNotify()
const { blockModOperation } = useGameOperationGate()
let readGeneration = 0

const statusText = computed(() => {
  if (error.value) return error.value
  const current = status.value
  if (!current) return ''
  if (current.legacy_patch) return t('settings.macControllersLegacy')
  if (!current.framework_installed) return t('settings.macControllersFramework')
  if (current.installation === 'conflict') return t('settings.macControllersConflict')
  if (current.installation === 'incomplete') return t('settings.macControllersIncomplete')
  if (current.installation === 'installed') return t('settings.macControllersActive')
  return t('settings.macControllersSupported')
})

async function refresh() {
  const generation = ++readGeneration
  reading.value = true
  status.value = null
  error.value = ''
  try {
    const next = await api.macosControllerStatus()
    if (generation === readGeneration) status.value = next
  } catch (reason) {
    if (generation === readGeneration) error.value = translateBackendMessage(backendMessageOf(reason))
  } finally {
    if (generation === readGeneration) reading.value = false
  }
}

watch(() => [props.gamePath, props.frameworkInstalled], refresh, { immediate: true })

async function change(change: MacControllerChange) {
  if (updating.value || reading.value || props.blocked || blockModOperation()) return
  updating.value = true
  try {
    const next = await api.updateMacControllers(change)
    if (!reading.value) status.value = next
    message.success(t('common.saved'))
  } catch (reason) {
    message.error(translateBackendMessage(backendMessageOf(reason)))
    await refresh()
  } finally {
    updating.value = false
  }
}
</script>

<template>
  <SettingsGroup :title="t('settings.macControllersTitle')">
    <SettingsRow
      :title="t('settings.macControllersSupport')"
      :icon="GameControllerOutline"
      :description="statusText"
      :description-title="statusText"
    >
      <template #right>
        <n-button size="small" :loading="reading" :disabled="updating" @click="refresh">
          {{ t('common.action.refresh') }}
        </n-button>
        <n-button
          v-if="status?.installation === 'installed' || status?.installation === 'incomplete'"
          size="small" :loading="updating" :disabled="blocked" @click="change({ action: 'uninstall' })"
        >
          {{ t('recycle.uninstall') }}
        </n-button>
        <n-button
          v-else size="small" type="primary" :loading="updating"
          :disabled="blocked || reading || !status || status.legacy_patch || !status.framework_installed || status.installation !== 'missing'"
          @click="change({ action: 'install' })"
        >
          {{ t('common.action.install') }}
        </n-button>
      </template>
    </SettingsRow>
    <SettingsRow
      v-if="status?.installation === 'installed' && !status.legacy_patch"
      :title="t('settings.macControllersLayout')"
      :description="t('settings.macControllersSwitchHint')"
      :description-title="t('settings.macControllersSwitchHint')"
    >
      <template #right>
        <n-radio-group
          :value="status.layout" size="small" :disabled="blocked || updating || !status.framework_installed"
          @update:value="layout => change({ action: 'set_layout', layout: layout === 'switch' ? 'switch' : 'stock' })"
        >
          <n-radio-button value="stock">{{ t('settings.macControllersStock') }}</n-radio-button>
          <n-radio-button value="switch">Switch</n-radio-button>
        </n-radio-group>
      </template>
    </SettingsRow>
  </SettingsGroup>
</template>

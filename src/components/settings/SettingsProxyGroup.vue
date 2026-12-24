<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { NButton, NInput, NSwitch } from 'naive-ui'
import { t } from '../../i18n'
import { api } from '../../services/tauri'
import { useDashboard } from '../../composables/useDashboardStore'
import { backendMessageOf } from '../../locale/backend'
import { demoActive } from '../../tutorial/demo'
import { useNotify } from '../../useNotify'
import type { PublicConfig, SettingsPatch } from '../../types'
import SettingsGroup from './SettingsGroup.vue'
import SettingsRow from './SettingsRow.vue'

const props = defineProps<{ config: PublicConfig | null; disabled: boolean }>()
const emit = defineEmits<{ saved: [config: PublicConfig]; saving: [value: boolean] }>()

const dashboard = useDashboard()
const message = useNotify()
const saving = ref(false)
const proxyEnabled = ref(false)
const proxyUrl = ref('')
const enabledDirty = ref(false)
const urlDirty = ref(false)
let disposed = false

const blocked = computed(() => saving.value || props.disabled || !props.config || demoActive.value)

watch(() => [props.config?.network.proxy_enabled, props.config?.network.proxy_url], () => {
  if (saving.value) return
  if (!enabledDirty.value) proxyEnabled.value = props.config?.network.proxy_enabled ?? false
  if (!urlDirty.value) proxyUrl.value = props.config?.network.proxy_url ?? ''
}, { immediate: true })

async function savePatch(patch: SettingsPatch, original: PublicConfig, restoreEnabledOnError: boolean) {
  if (blocked.value || disposed) return
  saving.value = true
  emit('saving', true)
  try {
    const result = await api.saveSettings(patch)
    if (disposed) return
    const latest = dashboard.config.value ?? props.config
    if (!latest) return

    // Merge only fields that still have the value captured before this request.
    // A later source or settings snapshot keeps any newer proxy value.
    const network = { ...latest.network }
    if (patch.proxy_enabled !== undefined && latest.network.proxy_enabled === original.network.proxy_enabled) {
      network.proxy_enabled = result.network.proxy_enabled
    }
    if (patch.proxy_url !== undefined && latest.network.proxy_url === original.network.proxy_url) {
      network.proxy_url = result.network.proxy_url
    }
    const saved = { ...latest, network }
    dashboard.applyConfigSnapshot(saved)
    proxyEnabled.value = saved.network.proxy_enabled
    if (patch.proxy_url !== undefined || !urlDirty.value) {
      proxyUrl.value = saved.network.proxy_url
      urlDirty.value = false
    }
    enabledDirty.value = false
    emit('saved', saved)
    if (!demoActive.value) message.success(t('common.saved'))
  } catch (reason) {
    if (restoreEnabledOnError) {
      proxyEnabled.value = original.network.proxy_enabled
      enabledDirty.value = false
    }
    if (!disposed && !demoActive.value) message.error(backendMessageOf(reason))
  } finally {
    saving.value = false
    if (!disposed) emit('saving', false)
  }
}

async function saveAddress() {
  if (blocked.value || !urlDirty.value || !props.config) return
  await savePatch({ proxy_url: proxyUrl.value }, props.config, false)
}

async function toggleProxy(value: boolean) {
  if (blocked.value || !props.config) return
  const original = props.config
  proxyEnabled.value = value
  enabledDirty.value = true
  // Always let the user turn off the proxy without saving an unvalidated draft.
  await savePatch(value && urlDirty.value
    ? { proxy_enabled: true, proxy_url: proxyUrl.value }
    : { proxy_enabled: value }, original, true)
}

function updateProxyUrl(value: string) {
  proxyUrl.value = value
  urlDirty.value = true
}

onBeforeUnmount(() => {
  disposed = true
  emit('saving', false)
})
</script>

<template>
  <SettingsGroup :title="t('settings.proxySettings')" data-testid="proxy-settings">
    <SettingsRow :title="t('settings.proxyEnabled')" :description="t('settings.proxyEnabledHint')">
      <template #right>
        <n-switch size="small" :value="proxyEnabled" :loading="saving" :disabled="blocked"
          :aria-label="t('settings.proxyEnabled')" data-testid="proxy-enabled"
          @update:value="toggleProxy" />
      </template>
    </SettingsRow>
    <SettingsRow :title="t('settings.proxyAddress')" :description="t('settings.proxyAddressHint')">
      <template #right>
        <div class="proxy-address-controls">
          <n-input :value="proxyUrl" :disabled="blocked" :placeholder="'127.0.0.1:7890'"
            :aria-label="t('settings.proxyAddress')" data-testid="proxy-url"
            @update:value="updateProxyUrl" @keydown.enter.prevent="saveAddress" />
          <n-button size="small" type="primary" :loading="saving" :disabled="blocked || !urlDirty"
            data-testid="proxy-save" @click="saveAddress">
            {{ t('common.action.save') }}
          </n-button>
        </div>
      </template>
    </SettingsRow>
  </SettingsGroup>
</template>

<style scoped>
.proxy-address-controls {
  display: flex;
  align-items: center;
  gap: 8px;
  width: min(430px, 100%);
}
.proxy-address-controls :deep(.n-input) {
  flex: 1;
  min-width: 0;
}
</style>

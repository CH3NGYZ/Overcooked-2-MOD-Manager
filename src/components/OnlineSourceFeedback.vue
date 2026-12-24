<script setup lang="ts" generic="T">
import { computed, ref } from 'vue'
import { NButton } from 'naive-ui'
import { RefreshOutline } from '@vicons/ionicons5'
import { t } from '../i18n'
import { backendMessageOf } from '../locale/backend'
import type { SourceGroupSource } from '../composables/useSourceGroupTree'
import AppModal from './AppModal.vue'

const props = defineProps<{ nodes: readonly SourceGroupSource<T>[]; loading?: boolean; disabled?: boolean }>()
const emit = defineEmits<{ refresh: [node: SourceGroupSource<T>]; refreshAll: [] }>()
const show = ref(false)
const failures = computed(() => props.nodes.filter(node => node.error || node.status === 'error'))

function failureReason(node: SourceGroupSource<T>) {
  if (!node.error) return t('tools.refreshFailed')
  const message = backendMessageOf(node.error)
  // MOD source errors already include the source name for their toast.
  const prefix = `${node.label}: `
  return message.startsWith(prefix) ? message.slice(prefix.length) : message
}
</script>

<template>
  <RefreshOutline v-if="loading" class="online-refresh-spin" width="14" height="14" role="img" :aria-label="t('common.loading')" />
  <n-button v-if="failures.length || show" size="tiny" quaternary type="error" aria-haspopup="dialog"
    :aria-label="t('source.refreshDetails')" class="source-details-trigger" @click="show = true">
    {{ t('common.action.details') }}
  </n-button>
  <AppModal v-model:show="show" :title="t('source.refreshDetails')" max-width="min(560px, 95vw)">
    <ul v-if="failures.length" class="source-errors">
      <li v-for="node in failures" :key="node.id" class="source-error-row">
        <div class="source-error-copy">
          <strong>{{ node.label }}</strong>
          <p>{{ failureReason(node) }}</p>
        </div>
        <n-button size="small" :aria-label="`${t('common.action.refresh')} · ${node.label}`"
          :disabled="disabled || loading" @click="emit('refresh', node)">
          {{ t('common.action.refresh') }}
        </n-button>
      </li>
    </ul>
    <p v-else class="muted" role="status">{{ t(loading ? 'common.loading' : 'source.noRefreshErrors') }}</p>
    <template #footer>
      <div class="source-details-actions">
        <n-button size="small" :disabled="disabled || loading" @click="emit('refreshAll')">
          {{ t('common.action.refreshAll') }}
        </n-button>
      </div>
    </template>
  </AppModal>
</template>

<style scoped>
.source-details-trigger { flex: 0 0 auto; }
.source-errors { list-style: none; padding: 0; margin: 0; }
.source-error-row { display: flex; align-items: start; gap: 12px; padding: 8px 0; }
.source-error-row + .source-error-row { border-top: 1px solid var(--oc2-divider); }
.source-error-copy { flex: 1; min-width: 0; overflow-wrap: anywhere; }
.source-error-copy p { margin: 4px 0 0; color: var(--oc2-text-2); white-space: pre-wrap; }
.source-details-actions { display: flex; justify-content: flex-end; }
</style>

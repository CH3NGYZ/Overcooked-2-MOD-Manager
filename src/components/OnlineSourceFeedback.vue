<script setup lang="ts" generic="T">
import { computed } from 'vue'
import { NAlert, NButton, NSpin } from 'naive-ui'
import { t } from '../i18n'
import { backendMessageOf } from '../locale/backend'
import type { SourceGroupSource } from '../composables/useSourceGroupTree'

const props = defineProps<{ nodes: SourceGroupSource<T>[]; disabled?: boolean }>()
const emit = defineEmits<{ refresh: [node: SourceGroupSource<T>] }>()
const sourceStates = computed(() => props.nodes.filter(node => node.error || node.status === 'error'
  || node.status === 'pending' || node.status === 'loading'))
</script>

<template>
  <template v-for="state in sourceStates" :key="state.id">
    <n-alert v-if="state.error || state.status === 'error'" type="error" :show-icon="true" class="source-error">
      <div class="source-feedback">
        <span>{{ state.label }}<template v-if="state.error">: {{ backendMessageOf(state.error) }}</template></span>
        <n-button size="tiny" :disabled="disabled" @click="emit('refresh', state)">{{ t('common.action.retry') }}</n-button>
      </div>
    </n-alert>
    <div v-else class="source-feedback source-loading" role="status">
      <n-spin size="small" aria-hidden="true" />{{ state.label }} · {{ t('common.loading') }}
    </div>
  </template>
</template>

<style scoped>
.source-error { margin: 10px 0; }
.source-feedback { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; overflow-wrap: anywhere; }
.source-loading { margin: 8px 0; color: var(--oc2-text-3); font-size: 13px; }
</style>

<script setup lang="ts" generic="T">
import { computed } from 'vue'
import { NCollapse, NCollapseItem, NButton, NTag, NAlert, NSpin } from 'naive-ui'
import { RefreshOutline } from '@vicons/ionicons5'
import SourceTitle from './SourceTitle.vue'
import SourceGroupSlot from './SourceGroupSlot.vue'
import { backendMessageOf } from '../locale/backend'
import { t } from '../i18n'
import type { SourceGroupSource } from '../composables/useSourceGroupTree'

const props = defineProps<{
  nodes: SourceGroupSource<T>[]
  /** 递归层通过稳定 getter 订阅根树，避免折叠插槽缓存旧数组。 */
  getTree?: () => SourceGroupSource<T>[]
  expanded: string[]
  parentId?: string
  /** Keep an index root's content/errors, but display its sources without a heading. */
  transparentRoot?: string
  disabled?: boolean
  busy: (node: SourceGroupSource<T>) => boolean
}>()
const emit = defineEmits<{
  refresh: [node: SourceGroupSource<T>]
  'update:expanded': [names: string[]]
}>()
defineSlots<{ default(props: { node: SourceGroupSource<T> }): unknown }>()
const currentNodes = computed(() => props.getTree?.() ?? props.nodes)
const getTree = () => currentNodes.value
const root = computed(() => !props.parentId && props.transparentRoot
  ? currentNodes.value.find(node => node.id === props.transparentRoot)
  : undefined)
const children = computed(() => {
  const known = new Set(currentNodes.value.map(node => node.id))
  return currentNodes.value.filter(node => node.id !== root.value?.id && (props.parentId
    ? node.parentId === props.parentId
    : !node.parentId || !known.has(node.parentId) || node.parentId === root.value?.id))
})
</script>

<template>
  <div class="source-directory">
  <SourceGroupSlot v-if="root" :get-tree="getTree" :source-id="root.id" v-slot="{ node }">
    <n-alert v-if="node.error || node.status === 'error'" type="error" :show-icon="true" class="source-error">
      <div class="source-feedback">
        <span v-if="node.error">{{ backendMessageOf(node.error) }}</span>
        <n-button size="tiny" :disabled="disabled" @click="emit('refresh', node)">{{ t('common.action.retry') }}</n-button>
      </div>
    </n-alert>
    <div v-else-if="node.status === 'pending' || node.status === 'loading'" class="source-feedback source-loading" role="status">
      <n-spin size="small" aria-hidden="true" />{{ t('common.loading') }}
    </div>
    <slot v-if="node.groups.length" :node="node" />
  </SourceGroupSlot>
  <n-collapse v-if="children.length" class="source-collapse" :expanded-names="expanded" @update:expanded-names="emit('update:expanded', $event)">
    <n-collapse-item v-for="entry in children" :key="entry.id" :name="entry.id">
      <template #header>
        <SourceGroupSlot :get-tree="getTree" :source-id="entry.id" v-slot="{ node }">
          <div class="source-head" :data-source-id="node.id">
            <SourceTitle :label="node.label" :note-i18n="node.note_i18n" />
            <n-tag size="tiny" :bordered="false">{{ node.count }}</n-tag>
            <n-button size="tiny" quaternary :loading="node.status === 'pending' || node.status === 'loading' || busy(node)"
              :disabled="disabled" @click.stop="emit('refresh', node)">
              <template #icon><RefreshOutline width="13" height="13" /></template>
            </n-button>
          </div>
        </SourceGroupSlot>
      </template>
      <SourceGroupSlot :get-tree="getTree" :source-id="entry.id" v-slot="{ node }">
        <n-alert v-if="node.error" type="error" :show-icon="true" class="source-error">{{ backendMessageOf(node.error) }}</n-alert>
        <slot v-if="node.groups.length" :node="node" />
      </SourceGroupSlot>
      <SourceDirectory :nodes="currentNodes" :get-tree="getTree" :expanded="expanded" :parent-id="entry.id" :disabled="disabled" :busy="busy"
        @refresh="emit('refresh', $event)" @update:expanded="emit('update:expanded', $event)">
        <template #default="scope"><slot v-bind="scope" /></template>
      </SourceDirectory>
    </n-collapse-item>
  </n-collapse>
  </div>
</template>

<style scoped>
.source-collapse { width: 100%; }
.source-directory { width: 100%; }
.source-collapse .source-collapse { margin-top: -4px; }
.source-directory :deep(.group-collapse) { margin-block-start: -4px; margin-inline-start: 14px; }
.source-directory :deep(.n-collapse-item .source-collapse > .n-collapse-item),
.source-directory :deep(.n-collapse-item .group-collapse > .n-collapse-item) { margin-inline-start: 0; }
.source-collapse .source-collapse:empty { display: none; }
.source-head { display: flex; align-items: center; gap: 8px; min-width: 0; }
.source-error { margin: 10px 0; }
.source-feedback { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; overflow-wrap: anywhere; }
.source-loading { margin: 8px 0; color: var(--oc2-text-3); font-size: 13px; }
</style>

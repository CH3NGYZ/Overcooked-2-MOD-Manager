<script setup lang="ts" generic="T">
import { computed } from 'vue'
import { NAlert, NButton, NCollapse, NCollapseItem, NSpin, NTag } from 'naive-ui'
import { RefreshOutline } from '@vicons/ionicons5'
import { t } from '../i18n'
import SourceGroupSlot from './SourceGroupSlot.vue'
import type { SourceGroupLeaf, SourceGroupSource } from '../composables/useSourceGroupTree'
import type { OnlineGlobalGroup } from '../onlineGlobalGroups'
import { backendMessageOf } from '../locale/backend'
import { tagColorFor, type TagTone } from '../theme'

const props = defineProps<{
  groups: OnlineGlobalGroup<T>[]
  getTree: () => SourceGroupSource<T>[]
  expanded: string[]
  disabled?: boolean
  sourceBusy: (node: SourceGroupSource<T>) => boolean
  groupBusy: (group: SourceGroupLeaf<T>) => boolean
  sourceBadge?: (node: SourceGroupSource<T>) => { text: string; tone: TagTone } | null
}>()
const emit = defineEmits<{
  'update:expanded': [names: string[]]
  'refresh-source': [node: SourceGroupSource<T>]
  'refresh-group': [group: SourceGroupLeaf<T>]
}>()
defineSlots<{ default(props: { node: SourceGroupSource<T>; group: SourceGroupLeaf<T>; items: T[] }): unknown }>()

const sourceStates = computed(() => props.getTree().filter(node => node.error
  || node.status === 'pending' || node.status === 'loading'))
</script>

<template>
  <div class="online-global-groups">
    <template v-for="state in sourceStates" :key="`state:${state.id}`">
      <n-alert v-if="state.error" type="error" :show-icon="true" class="source-error">
        <div class="source-feedback">
          <span>{{ state.label }}: {{ backendMessageOf(state.error) }}</span>
          <n-button size="tiny" :disabled="disabled" @click="emit('refresh-source', state)">{{ t('common.action.retry') }}</n-button>
        </div>
      </n-alert>
      <div v-else class="source-feedback source-loading" role="status">
        <n-spin size="small" aria-hidden="true" />{{ state.label }} · {{ t('common.loading') }}
      </div>
    </template>

    <n-collapse :expanded-names="expanded" class="group-collapse" @update:expanded-names="emit('update:expanded', $event)">
      <n-collapse-item v-for="row in groups" :key="row.key" :name="row.key">
        <template #header>
          <SourceGroupSlot :get-tree="getTree" :source-id="row.sourceId" :group-key="row.key" v-slot="{ node, group }">
            <div class="group-head">
              <span>{{ group.label || node.label }}</span>
              <n-tag v-if="sourceBadge?.(node)" size="tiny" :bordered="false"
                :color="tagColorFor(sourceBadge(node)!.tone)">{{ sourceBadge(node)!.text }}</n-tag>
              <small v-if="!node.flat && group.label" class="source-label" :title="node.label">{{ node.label }}</small>
              <n-tag size="tiny" :bordered="false">{{ group.items.length }}</n-tag>
              <n-button size="tiny" quaternary class="group-refresh" :loading="sourceBusy(node) || groupBusy(group)"
                :disabled="disabled" :title="t('common.action.refresh')" @click.stop="emit('refresh-group', group)">
                <template #icon><RefreshOutline width="12" height="12" /></template>
              </n-button>
            </div>
          </SourceGroupSlot>
        </template>
        <SourceGroupSlot :get-tree="getTree" :source-id="row.sourceId" :group-key="row.key" v-slot="{ node, group }">
          <slot :node="node" :group="group" :items="row.items" />
        </SourceGroupSlot>
      </n-collapse-item>
    </n-collapse>
  </div>
</template>

<style scoped>
.online-global-groups { width: 100%; }
.source-label { flex: 0 1 180px; min-width: 0; overflow: hidden; color: var(--oc2-text-3); font-size: 11px; text-overflow: ellipsis; white-space: nowrap; }
.source-error { margin: 10px 0; }
.source-feedback { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; overflow-wrap: anywhere; }
.source-loading { margin: 8px 0; color: var(--oc2-text-3); font-size: 13px; }
</style>

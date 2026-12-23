<script setup lang="ts">
import { t } from '../i18n'
import { tagColorForAny } from '../theme'
import type { StatusSummary } from '../statusTags'

defineProps<{ entries: readonly StatusSummary[]; active: string | null }>()
const emit = defineEmits<{ toggle: [key: string] }>()

function statusStyle(tone: StatusSummary['tone']) {
  const { color, textColor } = tagColorForAny(tone)
  return { backgroundColor: color, color: textColor }
}
</script>

<template>
  <span v-if="entries.length" class="header-tag-group">
    <button v-for="entry in entries" :key="entry.key" type="button" class="status-filter state-tag state-tag--link"
      :class="{ 'state-tag--active': active === entry.key }" :style="statusStyle(entry.tone)"
      :aria-pressed="active === entry.key" :title="t('common.filterByStatus')" @click="emit('toggle', entry.key)">
      {{ entry.count }} {{ t(entry.text) }}
    </button>
  </span>
</template>

<style scoped>
.header-tag-group { flex-wrap: wrap; min-width: 0; }
.status-filter { font-family: inherit; white-space: nowrap; }
.status-filter:focus-visible { outline: 2px solid var(--oc2-text-1); outline-offset: 2px; }
</style>

<script setup lang="ts">
import { LockClosedOutline, LockOpenOutline, PersonOutline, RemoveOutline, SchoolOutline } from '@vicons/ionicons5'
import { t } from '../../i18n'
import type { ChefPrivacyKind } from '../../diychef/draft'

defineProps<{ kind: ChefPrivacyKind; name: string; private: boolean | null; frozen: boolean; showKind?: boolean }>()
const emit = defineEmits<{ toggle: [makePrivate: boolean] }>()
</script>

<template>
  <span class="chef-privacy-control" @pointerdown.stop @pointerup.stop @click.stop @dragstart.stop.prevent @contextmenu.stop.prevent>
    <button v-if="private !== null" type="button" class="chef-privacy-lock" :disabled="frozen" :aria-pressed="private"
      :aria-label="t(kind === 'chef' ? 'diychef.chefPrivacy' : 'diychef.hatPrivacy', { name })"
      :title="t(kind === 'chef' ? 'diychef.chefPrivacy' : 'diychef.hatPrivacy', { name })"
      @keydown.enter.stop @keydown.space.stop @click.stop="emit('toggle', !private)">
      <component :is="kind === 'chef' ? PersonOutline : SchoolOutline" v-if="showKind" aria-hidden="true" />
      <LockClosedOutline v-if="private" aria-hidden="true" /><LockOpenOutline v-else aria-hidden="true" />
    </button>
    <span v-else class="chef-privacy-lock" role="img" :aria-label="t(kind === 'chef' ? 'diychef.chefPrivacyUnavailable' : 'diychef.hatPrivacyUnavailable')"
      :title="t(kind === 'chef' ? 'diychef.chefPrivacyUnavailable' : 'diychef.hatPrivacyUnavailable')">
      <component :is="kind === 'chef' ? PersonOutline : SchoolOutline" v-if="showKind" aria-hidden="true" />
      <RemoveOutline aria-hidden="true" />
    </span>
  </span>
</template>

<style scoped>
.chef-privacy-control { display: inline-flex; flex: 0 0 auto; }
.chef-privacy-lock { display: inline-flex; align-items: center; justify-content: center; gap: 2px; min-width: 28px; min-height: 28px; padding: 0 4px; border: 1px solid var(--oc2-row-line); border-radius: 6px; background: var(--oc2-row); color: var(--oc2-text-3); }
button.chef-privacy-lock:not(:disabled) { cursor: pointer; }
button.chef-privacy-lock[aria-pressed='true'], button.chef-privacy-lock:hover:not(:disabled) { color: var(--oc2-accent); }
button.chef-privacy-lock:focus-visible { outline: 2px solid var(--oc2-accent); outline-offset: -2px; }
.chef-privacy-lock svg { width: 14px; height: 14px; }
</style>

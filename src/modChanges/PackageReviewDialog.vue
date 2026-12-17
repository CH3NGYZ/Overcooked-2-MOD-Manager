<script setup lang="ts">
import { computed, shallowRef, watch } from 'vue'
import { NButton, NTag } from 'naive-ui'
import AppModal from '../components/AppModal.vue'
import MarkdownBody from '../components/MarkdownBody.vue'
import { locale, t } from '../i18n'
import { packageReleaseBody } from '../packageReleaseNotes'
import { installNoteKey, type InstallNote } from './planNotes'
import type { PackageReviewRelease } from './store'

const props = withDefaults(defineProps<{
  notes: readonly InstallNote[]
  release?: PackageReviewRelease
  show?: boolean
  reviewKey?: string
  preflight?: boolean
  applyOnRead?: boolean
}>(), { show: true })
const emit = defineEmits<{ continue: [notes: readonly InstallNote[]]; cancel: []; afterLeave: [] }>()
const REVIEW_END_TOLERANCE_PX = 10
const reviewBody = shallowRef<HTMLElement | null>(null)
const reachedEnd = shallowRef(false)
const target = computed(() => props.release?.releases.at(-1))
const releaseNotes = computed(() => (props.release?.releases ?? []).map(entry => ({
  ...entry, body: packageReleaseBody(entry.body, locale.value),
})))
const reviewContent = computed(() => JSON.stringify([props.show, props.reviewKey, props.applyOnRead,
  props.release?.name, props.release?.installedTag, props.notes.map(installNoteKey), releaseNotes.value, locale.value]))

watch([reviewBody, reviewContent], ([body], _, onCleanup) => {
  reachedEnd.value = false
  if (!props.show || !body) return
  const scroll = body.closest<HTMLElement>('[data-scroll-container]')
  if (!scroll) return

  let active = true
  const checkEnd = () => {
    if (active && !reachedEnd.value && scroll.clientHeight > 0
      && scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop <= REVIEW_END_TOLERANCE_PX) {
      reachedEnd.value = true
    }
  }
  scroll.addEventListener('scroll', checkEnd, { passive: true })
  const observer = new ResizeObserver(checkEnd)
  observer.observe(scroll)
  observer.observe(body)
  checkEnd()
  onCleanup(() => {
    active = false
    scroll.removeEventListener('scroll', checkEnd)
    observer.disconnect()
  })
}, { flush: 'post' })

function continueReading() {
  if (props.show && reachedEnd.value) emit('continue', props.notes)
}
</script>

<template>
  <AppModal :show="show" :title="t(notes.length ? 'dialogs.readModNoteFirst' : 'dialogs.packageReleaseNotes')"
    max-width="min(640px, 94%)" max-height="90%" :mask-closable="false" card-class="package-review-modal"
    @update:show="(visible: boolean) => { if (!visible) emit('cancel') }" @after-leave="emit('afterLeave')">
    <div ref="reviewBody" class="package-review" :data-package-preflight="preflight ? '' : undefined">
      <div v-if="release" class="package-review-heading">
        <h3>{{ release.name }}</h3>
        <div v-if="target" class="package-review-version">
          <span v-if="release.installedTag && release.installedTag !== target.tag" class="muted">{{ release.installedTag }} →</span>
          <strong>{{ target.tag }}</strong>
          <NTag v-if="target.prerelease" size="small" type="warning" data-package-preflight-kind="prerelease">
            {{ t('modsOnline.preRelease') }}
          </NTag>
        </div>
      </div>
      <article v-for="article in notes" :key="article.id" class="package-review-entry" data-package-preflight-kind="install-note">
        <h3 v-if="!release">{{ article.name }}</h3>
        <MarkdownBody :source="article.text" />
      </article>
      <section v-if="releaseNotes.length" data-package-preflight-kind="release-notes">
        <article v-for="entry in releaseNotes" :key="entry.tag" class="package-review-entry" :data-package-release-tag="entry.tag">
          <h4>{{ entry.tag }} <small v-if="entry.prerelease && entry.tag !== target?.tag">{{ t('modsOnline.preRelease') }}</small></h4>
          <MarkdownBody v-if="entry.body.trim()" :source="entry.body" />
          <p v-else class="muted">{{ t('dialogs.noReleaseNotesWereProvided') }}</p>
        </article>
      </section>
      <p v-else-if="!notes.length" class="muted">{{ t('dialogs.noReleaseNotesWereProvided') }}</p>
    </div>
    <template #footer>
      <div class="package-review-actions">
        <NButton data-package-preflight-action="cancel" @click="emit('cancel')">{{ t('common.action.cancel') }}</NButton>
        <NButton type="primary" :disabled="!reachedEnd" data-package-preflight-action="continue" @click="continueReading">
          {{ t(!reachedEnd ? 'dialogs.scrollToContinue' : applyOnRead ? 'modChanges.readAndApply' : 'dialogs.continueAfterReading') }}
        </NButton>
      </div>
    </template>
  </AppModal>
</template>

<style scoped>
.package-review { min-width: 0; overflow-wrap: anywhere; }
.package-review-heading { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 6px 14px; margin-bottom: 12px; }
.package-review-version { display: flex; flex-wrap: wrap; align-items: center; gap: 5px; }
h3, h4, p { margin: 0; }
h4, .package-review-entry h3 { margin-bottom: 6px; }
h4 small { margin-inline-start: 4px; color: var(--oc2-text-3); }
.package-review-entry { border-radius: 8px; background: var(--oc2-sunken); border: 1px solid var(--oc2-divider); padding: 10px 12px; }
.package-review-entry + .package-review-entry { margin-top: 8px; }
.package-review-actions { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; }
</style>

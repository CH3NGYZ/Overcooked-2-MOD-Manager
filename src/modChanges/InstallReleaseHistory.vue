<script setup lang="ts">
import { NTag } from 'naive-ui'
import MarkdownBody from '../components/MarkdownBody.vue'
import { locale, t } from '../i18n'
import { packageReleaseBody } from '../packageReleaseNotes'
import type { PackageReviewRelease } from './store'

defineProps<{ release: PackageReviewRelease }>()
</script>

<template>
  <details class="install-release-history" data-install-release-history>
    <summary>{{ t('dialogs.packageReleaseNotes') }} · {{ release.name }}</summary>
    <p v-if="release.installedTag && release.installedTag !== release.releases.at(-1)?.tag">
      {{ release.installedTag }} → {{ release.releases.at(-1)?.tag }}
    </p>
    <article v-for="entry in release.releases" :key="entry.tag">
      <h4>{{ entry.tag }} <NTag v-if="entry.prerelease" size="small" type="warning">{{ t('modsOnline.preRelease') }}</NTag></h4>
      <MarkdownBody v-if="entry.body.trim()" :source="packageReleaseBody(entry.body, locale)" />
      <p v-else>{{ t('dialogs.noReleaseNotesWereProvided') }}</p>
    </article>
    <p v-if="!release.releases.length">{{ t('dialogs.noReleaseNotesWereProvided') }}</p>
  </details>
</template>

<style scoped>
.install-release-history { min-width: 0; overflow-wrap: anywhere; }
.install-release-history article { margin-block: 8px; }
.install-release-history h4 { margin: 0 0 4px; }
</style>

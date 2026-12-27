import { computed, ref, shallowRef, watch } from 'vue'
import { appUpdateBlocksOperations, appUpdateState } from '../appUpdateState'
import { demoActive } from '../tutorial/demo'
import { useModChanges } from './store'
import { isChangePlanLocked } from './workflow'
import type { TransactionRecoveryEntry } from './transactionRecoveryTypes'

export const transactionRecoveries = shallowRef<TransactionRecoveryEntry[]>([])
export const transactionRecoveryVisible = ref(false)
export const transactionRecoveryLoading = ref(false)
export const transactionRecoveryReadError = shallowRef<unknown>(null)

watch(transactionRecoveries, (records, previous) => {
  const changes = useModChanges()
  const state = changes.state.value
  if (!state?.installation) return
  const affected = state.plan?.recovery_conflicts?.map(conflict => conflict.transaction_id)
  if (previous.some(record => affected?.includes(record.id)
    && !records.some(next => next.id === record.id && next.revision === record.revision))) {
    changes.invalidateRecoveryApproval()
  }
}, { flush: 'sync' })

export function transactionRecoveryUnavailable() {
  const unavailable = appUpdateBlocksOperations() ? appUpdateState.recoveryPending !== 'transaction' : demoActive.value
  return unavailable || isChangePlanLocked(useModChanges().state.value?.phase)
}

export const showTransactionRecovery = computed(() => transactionRecoveryVisible.value && !transactionRecoveryUnavailable())

export function openTransactionRecovery() {
  if (!transactionRecoveryUnavailable()) transactionRecoveryVisible.value = true
}

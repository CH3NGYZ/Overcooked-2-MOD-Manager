import { computed, shallowRef, watch } from 'vue'
import { refreshFailureMessage, type RefreshFailure, type RefreshOutcome, type RefreshState, type RefreshTrigger } from './refreshState.ts'
import type { ReleaseInfo } from './types'

/**
 * 「刷一个带 Release 的条目」与「刷一批」—— MOD 仓库与地图条目共用这一份实现。
 *
 * ## 为什么两个域能共用
 *
 * 它们本质上是同一种东西：GitHub / Gitee 上的一个仓库，要拉的是它的 Release
 * 列表，结论是「有没有比本地新的版本」。后端虽然给了两条命令
 * （`refresh_mod_repository` / `refresh_map_releases`），但形状完全一致：
 * 请求 → 成功后写回这个条目的缓存 → 失败后把这个条目标成出错 → 无论哪种
 * 都关掉它自己的「刷新中」标志。
 *
 * 之前这两段各写一份，差别只在「把结果写回哪里」和「失败文案怎么拼」。
 * 结果就是同一个 4 并发上限、同一套「跳过正在刷的」规则维护了两遍，
 * 改一处忘一处时表现为两边的刷新节奏对不上。
 *
 * ## 「刷一个回来一个」由结构保证
 *
 * 单个条目一旦拿到自己的结果就**当场**写回并清掉自己的标志
 * （`refreshReleaseItem`），批次只是把它们按并发上限排队 —— 没有任何一步
 * 需要等别的条目。失败同样当场落地：成功后写缓存、失败后写 `last_error`，
 * 两者都在关标志之前完成，卡片不会先变成「不是刷新中、结论还是旧的」，
 * 再补一次更新。
 *
 * ## 什么不在这里
 *
 * **源文档层**（map: `refreshMapSources` 一次性重拉整棵树；repo: 逐源 TOML
 * + 递归子源 + 内置快照回退 + 社区发现）。那部分后端的命令与语义本来就不同，
 * 硬合并会得到一个充满 `if (domain === ...)` 的伪通用层；它们各自在域适配器里，
 * 但共用同一个状态机的源级标志（`runSource`）。
 */

/** 能被刷新的条目：只要有稳定 id，长度/版本由调用方自己拿。 */
export interface ReleaseItem {
  id: string
}

/** Source loading is the only phase barrier. Release refresh itself supplies
 * update evidence; each result publishes immediately, including bound items
 * prioritized by the domain. No second API pass or local scan is needed. */
export async function runSourceReleaseRefresh(options: {
  state: RefreshState
  trigger: RefreshTrigger
  prepare: () => Promise<string[]>
  refresh: () => Promise<RefreshOutcome>
}): Promise<RefreshOutcome> {
  const { state, trigger } = options
  if (state.schedulingPaused.value) return { trigger, refreshed: 0, updated: 0, errors: [], finishedAt: Date.now() }
  const ticket = state.generation.value
  state.beginBatch(trigger)
  state.preparingSources.value = true
  try {
    const errors = await options.prepare()
    if (ticket !== state.generation.value) return { trigger, refreshed: 0, updated: 0, errors: [], finishedAt: Date.now() }
    state.preparingSources.value = false
    state.setEntryStateUnavailable(false)
    // Calling refresh synchronously queues every target before Vue renders.
    const result = await options.refresh()
    if (ticket !== state.generation.value) return { trigger, refreshed: 0, updated: 0, errors: [], finishedAt: Date.now() }
    const outcome = { ...result, trigger, errors: [...errors, ...result.errors], finishedAt: Date.now() }
    state.publishOutcome(outcome)
    return outcome
  } finally {
    state.preparingSources.value = false
    state.setEntryStateUnavailable(false)
    state.endBatch(trigger)
  }
}

/**
 * 「刷一个条目」要做的三件事：怎么请求、成功写回哪里、失败写回哪里。
 *
 * 两个域只提供这三个回调，其余（标志、并发、结果收集）都在这里。
 */
export interface ReleaseFetchSpec<T extends ReleaseItem, R = ReleaseInfo[]> {
  /** 请求这一条的最新 Release；抛错即按失败处理（两个 IPC 命令本身就是抛错的）。 */
  fetch: (item: T, onPage?: () => void, fallbackFrom?: T) => Promise<R>
  /** In the map catalog, only same-pass backend evidence authorizes peers. */
  fallbackCandidates?: (first: T) => readonly T[] | Promise<readonly T[]>
  fallbackApply?: (item: T, releases: R, first: T) => boolean
  /**
   * 成功写回：把结果落到这个条目自己的缓存上。
   *
   * 必须只改这一个条目（其余条目沿用原对象）：整批刷新期间每个条目都会
   * 走一遍这里，整体替换快照会让所有卡片跟着抖一次。
   */
  apply?: (item: T, releases: R) => void
  /**
   * 失败写回：把这个条目标成出错，让卡片立刻显示「刷新失败」。
   *
   * 不写的话，同一批里成功的条目一个个变，失败的会一直挂着上一轮的
   * 「最新版」，直到整批结束、后端重扫才一起变 —— 又变成「一批一起回来」。
   */
  fail?: (item: T, message: string) => void
  /**
   * 失败文案（`<仓库名>: <原因>`）。
   *
   * 由域自己拼：仓库要说清「哪个仓库失败」，地图那边的文案里已经带了标题，
   * 强行统一反而会少信息。
   */
  errorText: (item: T, reason: unknown) => string
  waitForPreparation?: boolean
}

export interface ReleaseBatchOptions<T extends ReleaseItem, R = ReleaseInfo[]> extends ReleaseFetchSpec<T, R> {
  /** 共享状态机（两个域各一个实例，同一种实现）。 */
  state: RefreshState
  items: readonly T[]
  trigger: RefreshTrigger
  concurrencyKey?: (item: T) => string
  /** 已安装优先排序：用户装过的条目排到队首（并发 4，排前面才先出结论）。 */
  prioritize?: (items: readonly T[]) => T[]
  /** 批次收尾（重读 Dashboard / 地图列表）；它跑完才开始统计「有新版」。 */
  finalize?: () => Promise<void>
  /** 统计「有新版」的条目数；必须在 `finalize` 之后读，否则是上一轮结论。 */
  countUpdated?: () => number
}

/**
 * 刷一个条目：点亮「刷新中」→ 请求 → 写回 → 关标志。
 *
 * 标志一定要在 `finally` 里关：请求抛错时留在「刷新中」会让按钮永远转下去。
 * 普通重复点击不请求；安装需要真实结果，因此加入已在途任务或提升排队优先级。
 */
export async function refreshReleaseItem<T extends ReleaseItem, R = ReleaseInfo[]>(
  state: RefreshState,
  item: T,
  spec: ReleaseFetchSpec<T, R>,
  options?: { priority?: boolean; key?: string; signal?: AbortSignal },
): Promise<string | null> {
  return refreshFailureMessage(await state.refreshItem(item.id, () => fetchReleaseItem(state, item, spec), options))
}

/** The backend sets this only after the selected repository's API routes fail. */
export function isReleaseSourceFailure(reason: unknown): reason is { message: string; release_source_failed: true } {
  return typeof reason === 'object' && reason !== null && 'release_source_failed' in reason && reason.release_source_failed === true
}

async function fetchReleaseItem<T extends ReleaseItem, R>(
  state: RefreshState,
  item: T,
  spec: ReleaseFetchSpec<T, R>,
): Promise<RefreshFailure | null> {
  const ticket = state.generation.value
  state.setItemFlag(item.id, true)
  try {
    if (state.preparingSources.value && spec.waitForPreparation !== false) {
      await new Promise<void>((resolve) => {
        const stop = watch(state.preparingSources, (preparing) => {
          if (!preparing) { stop(); resolve() }
        }, { flush: 'sync' })
      })
    }
    if (ticket !== state.generation.value) return null
    const releases = await spec.fetch(item)
    if (ticket !== state.generation.value) return null
    /*
     * 写回必须早于关标志：反过来会先出现一帧「不在刷新中、但结论还是旧的」，
     * 然后才被这次的结果替换 —— 看起来像闪了一下旧状态。
     */
    spec.apply?.(item, releases)
    return null
  } catch (reason) {
    if (ticket !== state.generation.value) return null
    const message = spec.errorText(item, reason)
    spec.fail?.(item, message)
    return isReleaseSourceFailure(reason) ? { message, releaseSourceFailed: true } : message
  } finally {
    // The queue still owns this ID until this worker returns, even after invalidation.
    state.setItemFlag(item.id, false)
  }
}

/**
 * 把一批里「用户装过的」排到队首，其余保持原顺序。
 *
 * 地图侧没有「安装清单」这样的统一入口（本地关卡集与地图条目是两套身份），
 * 所以由页面把绑定上的地图 id 传进来；MOD 侧直接复用
 * `modRepositoryPriority.prioritizeInstalledModRepositories`。
 */
export function prioritizeByIds<T extends ReleaseItem>(
  items: readonly T[],
  ids: ReadonlySet<string>,
): T[] {
  if (!ids.size) return [...items]
  const first: T[] = []
  const rest: T[] = []
  for (const item of items) {
    if (ids.has(item.id)) first.push(item)
    else rest.push(item)
  }
  return [...first, ...rest]
}

/**
 * 刷一批条目：已安装优先 → 去重 → 4 并发 → 逐条落地 → 聚合并写结果。
 *
 * 每个条目走的就是 `fetchReleaseItem` —— 与用户单独点某一条的刷新是
 * 同一份逻辑，批次**不**参与单条结果的落地，只负责排队与最后的统计。
 * 去重、跳过正在刷的、并发上限、结果统计全部由状态机负责；
 * 这里只把「域的顺序偏好」和「一个条目怎么刷」交进去。
 */
export function runReleaseBatch<T extends ReleaseItem, R = ReleaseInfo[]>(
  options: ReleaseBatchOptions<T, R>,
): Promise<RefreshOutcome> {
  const items = options.prioritize ? options.prioritize(options.items) : options.items
  return options.state.runBatch({
    items,
    idOf: (item) => item.id,
    concurrencyKey: options.concurrencyKey,
    worker: (item) => fetchReleaseItem(options.state, item, options),
    trigger: options.trigger,
    finalize: options.finalize,
    countUpdated: options.countUpdated,
  })
}

type ReleaseSourceGroup<T> = { key: string; refreshOrder: readonly T[] }
export type ReleaseSourceSelection = { id: string; failedIds: readonly string[]; attempt: number }
type SourceChain<T> = {
  key: string
  attempt: number
  scope: string
  first: T
  candidates: readonly T[]
  dynamic: boolean
  stamp: string
}

/** Resolve configured alternatives only after the first source exhausts its API routes. */
export function createReleaseSourceFallback<T extends ReleaseItem>(state: RefreshState, options: {
  groups: () => readonly ReleaseSourceGroup<T>[]
  scope: () => string
  binding: (item: T) => string
  concurrencyKey?: (item: T) => string
}) {
  let attempt = 0
  const running = shallowRef(new Map<string, SourceChain<T>>())
  const selected = shallowRef(new Map<string, { chain: SourceChain<T>; binding: string; value: ReleaseSourceSelection }>())
  const scope = () => `${state.generation.value}:${options.scope()}`
  const groups = computed(() => {
    const byId = new Map<string, ReleaseSourceGroup<T>>()
    for (const group of options.groups()) for (const item of group.refreshOrder) byId.set(item.id, group)
    return byId
  })
  const stamp = (group?: ReleaseSourceGroup<T>) => group ? JSON.stringify(group.refreshOrder.map(options.binding)) : ''
  const chainFor = (item: T, dynamic: boolean): SourceChain<T> => {
    const group = groups.value.get(item.id)
    return { key: group?.key ?? `single:${item.id}`, attempt: ++attempt, scope: scope(), first: item, dynamic,
      candidates: dynamic ? [] : group?.refreshOrder.filter(peer => peer.id !== item.id) ?? [], stamp: stamp(group) }
  }
  const sameScope = (chain: SourceChain<T>) => chain.scope === scope() && !state.schedulingPaused.value
  const current = (chain: SourceChain<T>) => {
    const group = groups.value.get(chain.first.id)
    const item = group?.refreshOrder.find(item => item.id === chain.first.id)
    // Catalog waves can add peers; the map command revalidates their exact binding.
    return sameScope(chain) && group?.key === chain.key && (chain.dynamic || stamp(group) === chain.stamp)
      && item && options.binding(item) === options.binding(chain.first)
  }
  const start = (chain: SourceChain<T>) => {
    if (chain.dynamic || chain.candidates.length) running.value = new Map(running.value).set(chain.key, chain)
  }
  const stop = (chain: SourceChain<T>) => {
    if (running.value.get(chain.key) !== chain) return
    const next = new Map(running.value)
    next.delete(chain.key)
    running.value = next
  }
  const pendingAttempt = ({ key }: Pick<ReleaseSourceGroup<T>, 'key'>) => {
    const chain = running.value.get(key)
    return chain && current(chain) ? chain.attempt : undefined
  }
  const active = (item: T) => {
    const group = groups.value.get(item.id)
    return !!group && !!pendingAttempt(group)
  }
  const fetchForChain = <R>(item: T, spec: ReleaseFetchSpec<T, R>) => state.refreshItem(item.id,
    () => fetchReleaseItem(state, item, spec), { key: options.concurrencyKey?.(item) })
  watch(scope, () => { selected.value = new Map() })

  async function recover<R>(chain: SourceChain<T>, failure: RefreshFailure, spec: ReleaseFetchSpec<T, R>) {
    if (typeof failure === 'string' || !sameScope(chain)) return failure
    const candidates = spec.fallbackCandidates ? await spec.fallbackCandidates(chain.first) : chain.candidates
    const failedIds = [chain.first.id]
    for (const item of candidates) {
      if (typeof failure === 'string' || !current(chain)) break
      if (failedIds.includes(item.id)) continue
      let displayed = false
      const publish = () => {
        if (displayed || !current(chain)) return
        displayed = true
        selected.value = new Map(selected.value).set(chain.key, {
          chain, binding: options.binding(item), value: { id: item.id, failedIds: [...failedIds], attempt: chain.attempt },
        })
      }
      let applied = false
      const result = await fetchForChain(item, { ...spec,
        fetch: item => current(chain) ? spec.fetch(item, publish, chain.first) : Promise.reject('source.repositoryConfigChanged'),
        apply: (item, releases) => {
          if (!current(chain)) return
          if (spec.fallbackApply) applied = spec.fallbackApply(item, releases, chain.first)
          else { spec.apply?.(item, releases); applied = true }
        },
        fail: (item, reason) => { if (!spec.fallbackApply && current(chain)) spec.fail?.(item, reason) },
      })
      if (!current(chain)) return result
      if (!result) {
        // A skipped refresh or a successful empty listing is not a winning source.
        if (!applied) break
        publish()
        return null
      }
      if (displayed) return result // Preserve live history when a later page fails.
      failure = result
      failedIds.push(item.id)
    }
    return failure
  }

  const onPrimarySuccess = <R>(chain: SourceChain<T>, spec: ReleaseFetchSpec<T, R>): ReleaseFetchSpec<T, R> => ({
    ...spec,
    apply: (item, releases) => {
      spec.apply?.(item, releases)
      const result = selected.value.get(chain.key)
      if (!result?.value.failedIds.includes(item.id) || !current(chain)) return
      const next = new Map(selected.value)
      next.delete(chain.key)
      selected.value = next
    },
  })

  async function refreshOne<R>(item: T, spec: ReleaseFetchSpec<T, R>): Promise<string | null> {
    if (active(item) || state.refreshing.value[item.id] || state.queued.value[item.id]) return null
    if (state.schedulingPaused.value) return null
    const chain = chainFor(item, !!spec.fallbackCandidates)
    start(chain)
    state.beginBatch('single')
    try {
      const failure = await fetchForChain(item, onPrimarySuccess(chain, spec))
      return failure && (chain.dynamic || chain.candidates.length)
        ? refreshFailureMessage(await recover(chain, failure, spec)) : refreshFailureMessage(failure)
    } finally {
      stop(chain)
      state.endBatch('single')
    }
  }

  async function runBatch<R>(batch: Omit<ReleaseBatchOptions<T, R>, 'state' | 'concurrencyKey'>) {
    const chainById = new Map<string, SourceChain<T>>()
    const seen = new Set<string>()
    const requested = new Map(batch.items.map(item => [item.id, item]))
    const items: T[] = []
    for (const item of batch.prioritize ? batch.prioritize(batch.items) : batch.items) {
      const group = groups.value.get(item.id)
      const first = group?.refreshOrder.map(peer => requested.get(peer.id)).find(Boolean) ?? item
      const chain = chainFor(first, !!batch.fallbackCandidates)
      if (seen.has(chain.key) || active(first) || state.refreshing.value[first.id] || state.queued.value[first.id]) continue
      seen.add(chain.key)
      chainById.set(first.id, chain)
      items.push(first)
      start(chain)
    }
    try {
      return await state.runBatch({ items, idOf: item => item.id, concurrencyKey: options.concurrencyKey,
        worker: item => fetchReleaseItem(state, item, onPrimarySuccess(chainById.get(item.id)!, batch)),
        recover: (item, failure) => recover(chainById.get(item.id)!, failure, batch),
        trigger: batch.trigger, finalize: batch.finalize, countUpdated: batch.countUpdated })
    } finally { for (const chain of chainById.values()) stop(chain) }
  }

  return { active, pendingAttempt, refreshOne, runBatch, selection: (group: ReleaseSourceGroup<T>): ReleaseSourceSelection | undefined => {
    const result = selected.value.get(group.key)
    if (!result || !current(result.chain)) return
    const item = group.refreshOrder.find(item => item.id === result.value.id)
    return item && options.binding(item) === result.binding ? result.value : undefined
  } }
}

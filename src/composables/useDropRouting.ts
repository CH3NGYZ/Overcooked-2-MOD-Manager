/**
 * 拖放的跨域路由：这个包到底属于 MOD 域还是地图域。
 *
 * 两个域用后端 `classify_drop_source` 判定：纯地图或含随包插件的地图走地图入口，
 * 独立 MOD 与地图同包时走 MOD 入口。
 *
 * 已分类的包自动交给对应域。跳转前暂存路径，目标页取走并继续准备；
 * 未识别的文件仍留在原页提示，转交不代表授权写入。
 */
import { shallowRef } from 'vue'
import { useRouter } from 'vue-router'
import { t } from '../i18n'
import { api } from '../services/tauri'
import { useNotify } from '../useNotify'
import { backendMessageOf } from '../locale/backend'

/** 拖放归属的两个域。 */
export type DropDomain = 'mod' | 'map'
export type InstallSourceEntry = 'picker' | 'drop' | 'routed'

/**
 * 跳转到另一个域之前暂存的待装路径。
 *
 * 模块级而不是路由参数：路径里有反斜杠、中文与空格，塞进 URL 要编码再解，
 * 而这里只有「跳一次、取一次」这一种用途，取走即清空，不会残留。
 */
const pendingDrop = shallowRef<{ path: string; domain: DropDomain } | null>(null)

/** 目标页取走属于自己域的待装路径；没有就返回 null。 */
export function takePendingDrop(domain: DropDomain): string | null {
  const pending = pendingDrop.value
  if (!pending || pending.domain !== domain) return null
  pendingDrop.value = null
  return pending.path
}

export function useDropRouting() {
  const router = useRouter()
  const message = useNotify()

  /**
   * 判断拖进来的文件是否属于当前域。
   *
   * 返回 `true`：交给当前域的安装流程；`false`：已经提示过或已经跳转，
   * 调用方必须停下（不要再打开来源卡片，也不要开始解析）。
   */
  async function acceptDrop(path: string, want: DropDomain): Promise<boolean> {
    let kind: Awaited<ReturnType<typeof api.classifyDropSource>>
    try {
      kind = await api.classifyDropSource(path)
    } catch (reason) {
      message.error(backendMessageOf(reason))
      return false
    }
    if (kind.kind === 'unknown') {
      message.warning(t('tools.unknownPackageHint'))
      return false
    }
    if (kind.kind === want) return true

    const target: DropDomain = kind.kind === 'map' ? 'map' : 'mod'
    const transfer = { path, domain: target }
    pendingDrop.value = transfer
    try {
      const failure = await router.push(target === 'map' ? { name: 'maps-online' } : { name: 'mods-online' })
      if (failure && pendingDrop.value === transfer) pendingDrop.value = null
    } catch (reason) {
      if (pendingDrop.value === transfer) pendingDrop.value = null
      message.error(backendMessageOf(reason))
    }
    return false
  }

  return { acceptDrop }
}

/**
 * 从 MOD 卡片卸载时，后端可能要求确认整包范围或只处理未托管的 DLL。
 * 两者共用确认后的重试流程，但只有前者可以提示整包删除。
 */
import { useDialog } from 'naive-ui'
import { api } from '../services/tauri'
import { useNotify } from '../useNotify'
import { t } from '../i18n'
import { backendMessageOf, translateBackendMessage } from '../locale/backend'
import { markDialogBusy } from '../dialogBusy'
import type { InstalledMod } from '../types'

export interface RemovalCopy {
  /** 确认框标题。 */
  title: string
  /** 确认框正文；参数是该 MOD 的显示名。 */
  body: (name: string) => string
  /** Only remove the clicked older DLL; never escalate to deleting its package. */
  duplicateOnly?: boolean
}

export interface ModRemovalOptions {
  /** 游戏运行时阻止 MOD 删除，并由宿主显示统一 Modal。 */
  gameBlocked?: () => boolean
  /**
   * 删除文案（随「删除后进回收站」设置变化）。
   *
   * 必须与真实行为一致：关掉回收站后删除就是抹掉文件，
   * 再提示「已移入回收站」会让人以为还能找回。
   */
  deleteCopy: () => { body: (name: string) => string; action: string; done: string }
  /** MOD 的显示名，用于确认文案。 */
  titleOf: (mod: InstalledMod) => string
  /** 忙碌标记（可选）：宿主用它驱动对应卡片的 loading。 */
  onBusy?: (mod: InstalledMod, busy: boolean) => void
  /** 卸载成功后刷新数据。 */
  onDone: () => void | Promise<void>
}

export function useModRemoval(options: ModRemovalOptions) {
  const dialog = useDialog()
  const message = useNotify()

  /**
   * 卸载一个本地 MOD。
   *
   * @param mod 目标 MOD（冲突卸载时它是「对方」，不是当前卡片那一项）
   * @param copy 覆盖默认文案；不传就是普通删除
   */
  function remove(mod: InstalledMod, copy?: RemovalCopy) {
    if (options.gameBlocked?.()) return
    const fallback = options.deleteCopy()
    const title = copy?.title ?? t('modsLocal.deleteMod')
    const instance = dialog.warning({
      title,
      content: copy ? copy.body(options.titleOf(mod)) : fallback.body(options.titleOf(mod)),
      positiveText: fallback.action,
      negativeText: t('recycle.cancel'),
      async onPositiveClick() {
        if (options.gameBlocked?.()) return false
        markDialogBusy(instance)
        options.onBusy?.(mod, true)
        try {
          const result = copy?.duplicateOnly
            ? await api.uninstallLocalMod(mod.dll_file, false, true)
            : await api.uninstallLocalMod(mod.dll_file)
          const wholePackage = result.requires_package_confirmation
          if (copy?.duplicateOnly && wholePackage) {
            message.error(translateBackendMessage(result.message))
            await options.onDone()
            return
          }
          if (wholePackage || result.requires_confirmation) {
            // 后端此时还没删任何东西（ok=false），确认后才带 allow_unmanaged 重试
            const count = result.package_mod_names?.length
            const confirmation = dialog.warning({
              title: wholePackage ? t('modsLocal.thisModBelongsToAPackage') : title,
              content: wholePackage && count
                ? t('modsLocal.itSharesAPackageWithModsDeleteThemTogether', { count })
                : translateBackendMessage(result.message),
              positiveText: wholePackage ? t('modsLocal.deletePackage') : fallback.action,
              negativeText: t('recycle.cancel'),
              async onPositiveClick() {
                if (options.gameBlocked?.()) return false
                markDialogBusy(confirmation)
                const confirmed = copy?.duplicateOnly
                  ? await api.uninstallLocalMod(mod.dll_file, true, true)
                  : await api.uninstallLocalMod(mod.dll_file, true)
                confirmed.ok
                  ? message.success(translateBackendMessage(confirmed.message) || fallback.done)
                  : message.error(translateBackendMessage(confirmed.message))
                await options.onDone()
              },
            })
          } else {
            result.ok
              ? message.success(translateBackendMessage(result.message) || fallback.done)
              : message.error(translateBackendMessage(result.message))
          }
          await options.onDone()
        } catch (reason) {
          message.error(backendMessageOf(reason))
        } finally {
          options.onBusy?.(mod, false)
        }
      },
    })
  }

  return { remove }
}

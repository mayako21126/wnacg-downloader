import { commands } from './bindings.ts'
import { useStore } from './store.ts'

interface Notify {
  onSuccess: (text: string) => void
  onError: (text: string) => void
}

type Store = ReturnType<typeof useStore>

/**
 * 打开详情：合集显示章节列表详情，普通漫画显示漫画详情。
 * 所有「点击封面/标题、输入ID」的入口都走这里，绝不创建下载任务。
 */
export async function openComicDetail(
  id: number,
  store: Store,
  onError: (text: string) => void,
): Promise<void> {
  const collectionResult = await commands.getCollection(id)
  if (collectionResult.status === 'error') {
    onError(`获取详情失败，请检查网络/代理：${JSON.stringify(collectionResult.error)}`)
    return
  }

  const collection = collectionResult.data
  if (collection !== null) {
    store.showCollection(collection)
    return
  }

  const result = await commands.getComic(id)
  if (result.status === 'error') {
    onError(`获取漫画详情失败：${JSON.stringify(result.error)}`)
    return
  }

  store.showComic(result.data)
}

/**
 * 如果 id 对应的是合集页，展开成列表里所有子漫画并为它们创建下载任务。
 * 返回 true 表示已经处理完（调用方不要再按单本漫画继续）；false 表示这是普通漫画。
 */
export async function downloadCollection(
  id: number,
  intervalMs: number,
  notify: Notify,
): Promise<boolean> {
  const idsResult = await commands.resolveComicIds(id)
  if (idsResult.status === 'error') {
    notify.onError(`解析合集失败，请检查网络/代理：${JSON.stringify(idsResult.error)}`)
    return true
  }

  const ids = idsResult.data
  if (ids.length <= 1) {
    return false
  }

  let created = 0
  for (const comicId of ids) {
    const result = await commands.getComic(comicId)
    if (result.status === 'error') {
      console.error(result.error)
      continue
    }
    if (result.data.isDownloaded) {
      continue
    }
    await commands.createDownloadTask(result.data)
    created++
    if (intervalMs > 0) {
      await new Promise((resolve) => setTimeout(resolve, intervalMs))
    }
  }
  notify.onSuccess(`检测到合集，共${ids.length}本，已创建${created}个下载任务`)
  return true
}

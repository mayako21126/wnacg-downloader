import { computed, defineComponent, onMounted, PropType, watch } from 'vue'
import { useStore } from '../store.ts'
import { Collection, Comic, commands, events } from '../bindings.ts'
import { path } from '@tauri-apps/api'
import { NEmpty, NButton, useMessage } from 'naive-ui'
import DownloadButton from '../components/DownloadButton.tsx'
import { downloadCollection } from '../collection.ts'

export default defineComponent({
  name: 'ComicPane',
  props: {
    searchByTag: {
      type: Function as PropType<(tagName: string, page: number) => Promise<void>>,
      required: true,
    },
  },
  setup(props) {
    const store = useStore()
    const message = useMessage()

    const onError = (text: string) => message.error(text)

    const detailId = computed<number | undefined>(
      () => store.pickedComic?.id ?? store.pickedCollection?.id,
    )
    const detailCover = computed<string | undefined>(
      () => store.pickedComic?.cover ?? store.pickedCollection?.cover,
    )
    const cover = computed<string | undefined>(() =>
      detailId.value === undefined ? undefined : store.covers.get(detailId.value),
    )

    async function loadDetailCover() {
      const id = detailId.value
      const url = detailCover.value
      if (id === undefined || url === undefined || url === '' || cover.value !== undefined) {
        return
      }
      await store.loadCover(id, url)
    }

    watch([() => store.pickedComic, () => store.pickedCollection], loadDetailCover)

    onMounted(async () => {
      await loadDetailCover()
      await events.downloadTaskEvent.listen(({ payload: downloadTaskEvent }) => {
        if (downloadTaskEvent.state !== 'Completed' || store.pickedComic === undefined) {
          return
        }
        store.pickedComic.isDownloaded = true
      })
    })

    async function showComicDirInFileManager(comic: Comic) {
      if (store.config === undefined) {
        return
      }

      const comicDir = await path.join(store.config.downloadDir, comic.title)

      const result = await commands.showPathInFileManager(comicDir)
      if (result.status === 'error') {
        console.error(result.error)
      }
    }

    async function downloadAll(collection: Collection) {
      await downloadCollection(collection.id, store.config?.batchDownloadIntervalMs ?? 0, {
        onSuccess: (text) => message.success(text),
        onError,
      })
    }

    function renderCollection(collection: Collection) {
      return (
        <div class="flex flex-col pl-2 h-full overflow-auto">
          <span class="font-bold text-xl box-border pt-2 px-2">{collection.title}</span>
          <div class="flex w-full box-border px-2">
            <img class="w-50 object-contain mr-4" src={cover.value} alt="" referrerpolicy="no-referrer" />
            <div class="flex flex-col w-full">
              <span>ID：{collection.id}</span>
              <span>分类：{collection.category}</span>
              <span>章节：{collection.chapters.length} 话</span>
              <div class="flex mt-auto">
                <NButton size="small" type="primary" onClick={() => downloadAll(collection)}>
                  下载全部（{collection.chapters.length} 本）
                </NButton>
              </div>
            </div>
          </div>

          <div class="font-bold box-border px-2 pt-2">章节列表</div>
          <div class="flex flex-col gap-1 box-border px-2 pb-2 overflow-auto">
            {collection.chapters.map((chapter, index) => (
              <div class="flex items-center gap-2" key={chapter.id}>
                <span class="flex-1 line-clamp-2 break-all">
                  {chapter.title || `第${index + 1}話`}
                </span>
                <span class="text-gray text-xs whitespace-nowrap">{chapter.id}</span>
                <DownloadButton size="tiny" comicId={chapter.id} comicDownloaded={false} />
              </div>
            ))}
          </div>
        </div>
      )
    }

    function renderComic(comic: Comic) {
      return (
        <div class="flex flex-col pl-2 h-full">
          <span class="font-bold text-xl box-border pt-2 px-2">{comic.title}</span>
          <div class="flex w-full box-border px-2">
            <img class="w-50 object-contain mr-4" src={cover.value} alt="" referrerpolicy="no-referrer" />
            <div class="flex flex-col w-full">
              <span>ID：{comic.id}</span>
              <span>分类：{comic.category}</span>
              <span>页数：{comic.imageCount}P</span>
              <div class="flex flex-col mt-auto gap-row-2">
                {comic.isDownloaded && (
                  <NButton size="small" onClick={() => showComicDirInFileManager(comic)}>
                    打开目录
                  </NButton>
                )}
                <DownloadButton
                  class="mt-auto"
                  size="small"
                  type="primary"
                  comicId={comic.id}
                  comicDownloaded={comic.isDownloaded === true}
                />
              </div>
            </div>
          </div>

          <div class="box-border px-2">
            <div class="font-bold">标签</div>
            <div class="flex flex-wrap gap-1">
              {comic.tags.map((tag) => (
                <NButton
                  key={tag.url}
                  round
                  size="tiny"
                  class="hover:scale-110 transition-transform duration-100"
                  onClick={() => props.searchByTag(tag.name, 1)}>
                  {tag.name}
                </NButton>
              ))}
            </div>
          </div>

          <div class="break-all box-border px-2" v-html={comic.intro} />
        </div>
      )
    }

    return () => {
      if (store.pickedCollection !== undefined) {
        return renderCollection(store.pickedCollection)
      }
      if (store.pickedComic === undefined) {
        return <NEmpty class="pt-2" description="请先选择漫画(漫画搜索、我的书架、本地库存)" />
      }
      return renderComic(store.pickedComic)
    }
  },
})

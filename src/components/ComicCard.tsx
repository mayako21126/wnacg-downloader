import { computed, defineComponent, onMounted, PropType } from 'vue'
import { useStore } from '../store.ts'
import { commands, Shelf } from '../bindings.ts'
import { path } from '@tauri-apps/api'
import { NButton, NCard, useMessage } from 'naive-ui'
import DownloadButton from './DownloadButton.tsx'
import { openComicDetail } from '../collection.ts'
import styles from './ComicCard.module.css'
import IconButton from './IconButton.tsx'
import { PhFolderOpen } from '@phosphor-icons/vue'

export default defineComponent({
  name: 'ComicCard',
  props: {
    comicId: {
      type: Number,
      required: true,
    },
    comicTitle: {
      type: String,
      required: true,
    },
    comicTitleHtml: {
      type: String,
      required: false,
    },
    comicCover: {
      type: String,
      required: true,
    },
    comicAdditionalInfo: {
      type: String,
      required: false,
    },
    comicDownloaded: {
      type: Boolean,
      required: true,
    },
    shelf: {
      type: Object as PropType<Shelf>,
      required: false,
    },
    comicFavoriteTime: {
      type: String,
      required: false,
    },
    getShelf: {
      type: Function as PropType<(shelfId: number, pageNum: number) => Promise<void>>,
      required: false,
    },
  },
  setup(props) {
    const store = useStore()
    const message = useMessage()

    const cover = computed<string | undefined>(() => store.covers.get(props.comicId))

    onMounted(async () => {
      if (cover.value !== undefined) {
        return
      }

      await store.loadCover(props.comicId, props.comicCover)
    })

    // 点击封面/标题一律打开详情（合集显示章节列表），下载只由下载按钮触发
    async function pickComic() {
      await openComicDetail(props.comicId, store, (text) => message.error(text))
    }

    async function showComicDirInFileManager() {
      if (store.config === undefined) {
        return
      }

      const comicDir = await path.join(store.config.downloadDir, props.comicTitle)

      const result = await commands.showPathInFileManager(comicDir)
      if (result.status === 'error') {
        console.error(result.error)
      }
    }

    return () => (
      <NCard hoverable class={`${styles.comicCard}`} content-style="padding: 0.25rem;">
        <div class="flex h-full">
          <img
            class="w-24 object-contain mr-4 cursor-pointer transition-transform duration-200 hover:scale-106"
            src={cover.value}
            alt=""
            referrerpolicy="no-referrer"
            onClick={pickComic}
          />
          <div class="flex flex-col w-full">
            <span
              class="font-bold text-lg line-clamp-3 cursor-pointer transition-colors duration-200 hover:text-blue-5"
              v-html={props.comicTitleHtml ?? props.comicTitle}
              onClick={pickComic}
            />
            {props.comicAdditionalInfo && (
              <span class="text-gray whitespace-pre-wrap">{props.comicAdditionalInfo}</span>
            )}
            {props.comicFavoriteTime && <span>收藏时间：{props.comicFavoriteTime}</span>}
            {props.shelf && props.getShelf && (
              <div>
                <span>所属书架：</span>
                {props.shelf.name !== '' && (
                  <NButton
                    size="tiny"
                    onClick={async () => {
                      if (props.shelf !== undefined && props.getShelf !== undefined) {
                        await props.getShelf(props.shelf.id, 1)
                      }
                    }}>
                    {props.shelf.name}
                  </NButton>
                )}
              </div>
            )}
            <div class="flex mt-auto">
              {props.comicDownloaded && (
                <IconButton title="打开下载目录" onClick={showComicDirInFileManager}>
                  <PhFolderOpen size={24} />
                </IconButton>
              )}
              <DownloadButton
                class="ml-auto"
                size="medium"
                type="primary"
                comicId={props.comicId}
                comicDownloaded={props.comicDownloaded}
              />
            </div>
          </div>
        </div>
      </NCard>
    )
  },
})

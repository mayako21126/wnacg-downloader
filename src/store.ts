import { defineStore } from 'pinia'
import { Collection, Comic, commands, Config, GetShelfResult, SearchResult, UserProfile } from './bindings.ts'
import { CurrentTabName, ProgressData } from './types.ts'
import { ref } from 'vue'

export const useStore = defineStore('store', () => {
  const config = ref<Config>()
  const userProfile = ref<UserProfile>()
  const pickedComic = ref<Comic>()
  const pickedCollection = ref<Collection>()
  const currentTabName = ref<CurrentTabName>('search')
  const progresses = ref<Map<number, ProgressData>>(new Map())
  const getShelfResult = ref<GetShelfResult>()
  const searchResult = ref<SearchResult>()
  const covers = ref<Map<number, string>>(new Map())

  // 详情只有一种：普通漫画或合集，切换时清空另一种，避免残留
  function showComic(comic: Comic) {
    pickedComic.value = comic
    pickedCollection.value = undefined
    currentTabName.value = 'comic'
  }

  function showCollection(collection: Collection) {
    pickedComic.value = undefined
    pickedCollection.value = collection
    currentTabName.value = 'comic'
  }

  async function loadCover(id: number, url: string) {
    const result = await commands.getCoverData(url)
    if (result.status === 'error') {
      console.error(result.error)
      return
    }
    const coverData: number[] = result.data
    const coverBlob = new Blob([new Uint8Array(coverData)])
    const cover = URL.createObjectURL(coverBlob)
    covers.value.set(id, cover)
  }

  return {
    config,
    userProfile,
    pickedComic,
    pickedCollection,
    currentTabName,
    progresses,
    getShelfResult,
    searchResult,
    covers,
    loadCover,
    showComic,
    showCollection,
  }
})

import { defineComponent, h, onMounted, ref } from 'vue'
import {
  NButton,
  NModal,
  NDialog,
  NInput,
  NInputGroup,
  NSelect,
  NSpin,
  NAlert,
  NText,
  NCheckbox,
  NDivider,
  useDialog,
  useMessage,
} from 'naive-ui'
import { open } from '@tauri-apps/plugin-dialog'
import { commands } from '../bindings.ts'
import { useStore } from '../store.ts'
import type {
  AuthorMap,
  ComicMoveDecision,
  DbSyncPreview,
  LibraryMergePreview,
  LibraryMovePreview,
  LibraryTagFixPreview,
  MergeGroup,
  MetadataTagFix,
  OrganizeItem,
} from '../bindings.ts'

export default defineComponent({
  name: 'OrganizeDialog',
  props: {
    showing: {
      type: Boolean,
      required: true,
    },
  },
  emits: {
    'update:showing': (_value: boolean) => true,
  },
  setup(props, { emit }) {
    const message = useMessage()
    const dialog = useDialog()
    const store = useStore()

    const loading = ref<boolean>(false)
    const executing = ref<boolean>(false)
    const sourceDir = ref<string>('')
    const authorMap = ref<AuthorMap | undefined>(undefined)
    // 整理项（可编辑）：疑似 cos 的项可在此切换归类到 cos 目录
    const organizeItems = ref<OrganizeItem[]>([])

    // ===== 合并已有目录 =====
    const mergeDir = ref<string>('')
    const mergePreview = ref<LibraryMergePreview | undefined>(undefined)
    const selectedGroups = ref<MergeGroup[]>([])

    // ===== 同步数据库 =====
    const dbPath = ref<string>('')
    const dbPreview = ref<DbSyncPreview | undefined>(undefined)
    const pendingSync = ref<boolean>(false)

    // ===== 移动到漫画库 =====
    const libraryDir = ref<string>('')
    const coverDir = ref<string>('')
    // ehem 界面标签实际读的元数据库 metadata.sqlite（setting.json 里 metadataPath 目录下）
    const metadataDbPath = ref<string>('')
    // 补全已入库旧记录的 metadata 标签
    const tagFixes = ref<MetadataTagFix[] | undefined>(undefined)
    // 扫描库内无标签漫画（从目录里的标签来源生成）
    const libraryTagPreview = ref<LibraryTagFixPreview | undefined>(undefined)
    const movePreview = ref<LibraryMovePreview | undefined>(undefined)
    const decisions = ref<ComicMoveDecision[]>([])
    const askMoveAfterOrganize = ref<boolean>(false)

    // ---- 路径记忆：改动即写回 config（AppContent 的 watch 会自动保存）----
    function remember() {
      if (!store.config) return
      store.config.organizeRefDir = sourceDir.value
      store.config.organizeMergeDir = mergeDir.value
      store.config.organizeDbPath = dbPath.value
      store.config.organizeLibraryDir = libraryDir.value
      store.config.organizeCoverDir = coverDir.value
      store.config.organizeMetadataDbPath = metadataDbPath.value
    }

    function setMergeDir(v: string) {
      mergeDir.value = v
      remember()
    }
    function setDbPath(v: string) {
      dbPath.value = v
      remember()
    }

    async function loadMap() {
      loading.value = true
      try {
        const result = await commands.getAuthorMap()
        if (result.status === 'error') {
          message.error(`读取映射表失败：${result.error.err_message}`)
          return
        }
        authorMap.value = result.data
        // 恢复上次选择的路径
        if (store.config) {
          sourceDir.value = store.config.organizeRefDir || result.data.sourceDir
          mergeDir.value = store.config.organizeMergeDir
          dbPath.value = store.config.organizeDbPath
          libraryDir.value = store.config.organizeLibraryDir
          coverDir.value = store.config.organizeCoverDir
          metadataDbPath.value = store.config.organizeMetadataDbPath
          // 漫画库/封面默认从映射表来源目录推导
          if (!libraryDir.value && result.data.sourceDir) libraryDir.value = result.data.sourceDir
          if (!coverDir.value && dbPath.value) {
            const parent = dbPath.value.replace(/[\\/][^\\/]*$/, '')
            coverDir.value = parent ? `${parent}\\cover` : ''
          }
          // 元数据库：优先用记住的路径；没记住时给个同目录占位，用户需按 setting.json
          // 的 metadataPath 改成真正那个（安装目录里的通常是空模板库）。
          if (!metadataDbPath.value && dbPath.value) {
            const parent = dbPath.value.replace(/[\\/][^\\/]*$/, '')
            metadataDbPath.value = parent ? `${parent}\\metadata.sqlite` : ''
          }
        } else {
          sourceDir.value = result.data.sourceDir
          libraryDir.value = result.data.sourceDir
        }
        await refreshPreview()
      } finally {
        loading.value = false
      }
    }

    async function refreshPreview() {
      const result = await commands.previewOrganize()
      if (result.status === 'error') {
        message.error(`生成整理预览失败：${result.error.err_message}`)
        return
      }
      // 保留一份可编辑副本（cos 归类是前端的调整）
      organizeItems.value = result.data.items.map((item) => ({ ...item }))
    }

    /** 切换某个疑似 cos 项：true=归入 cos 目录，false=按作者目录 */
    function setCos(item: OrganizeItem, toCos: boolean) {
      const target = organizeItems.value.find((x) => x.source === item.source)
      if (!target) return
      if (toCos) {
        target.targetDir = 'cos'
      } else {
        target.targetDir = `[${target.canonicalAuthor}]`
      }
    }

    function isCos(item: OrganizeItem): boolean {
      return organizeItems.value.find((x) => x.source === item.source)?.targetDir === 'cos'
    }

    /** 批量：把所有疑似 cos 项设为归类/不归类 */
    function setAllCos(toCos: boolean) {
      for (const item of organizeItems.value) {
        if (!item.likelyCos) continue
        item.targetDir = toCos ? 'cos' : `[${item.canonicalAuthor}]`
      }
    }

    async function rescan() {
      if (sourceDir.value.trim() === '') {
        message.warning('请先填写参考库目录')
        return
      }
      loading.value = true
      try {
        const result = await commands.scanAuthorMap(sourceDir.value.trim())
        if (result.status === 'error') {
          message.error(`扫描参考库失败：${result.error.err_message}`)
          return
        }
        authorMap.value = result.data
        remember()
        await refreshPreview()
        message.success(
          `扫描完成，映射 ${result.data.mappings.length} 条，多名字作者 ${result.data.ambiguities.length} 组（默认合并，可调整）`,
        )
      } finally {
        loading.value = false
      }
    }

    async function resolve(base: string, canonical: string) {
      const result = await commands.resolveAuthorAmbiguity(base, canonical)
      if (result.status === 'error') {
        message.error(`保存选择失败：${result.error.err_message}`)
        return
      }
      authorMap.value = result.data
      await refreshPreview()
      message.success(`已将「${base}」统一为「${canonical}」`)
    }

    async function execute() {
      const items: OrganizeItem[] = organizeItems.value
      if (items.length === 0) {
        message.warning('没有需要整理的条目')
        return
      }
      executing.value = true
      try {
        const result = await commands.executeOrganize(items)
        if (result.status === 'error') {
          message.error(`整理失败：${result.error.err_message}`)
          return
        }
        const { moved, failed } = result.data
        if (failed.length > 0) {
          message.warning(`整理完成：移动 ${moved} 项，${failed.length} 项失败（${failed[0]}）`)
        } else {
          message.success(`整理完成，共移动 ${moved} 项`)
        }
        await refreshPreview()
        // 整理完成后询问是否移动到漫画库
        if (moved > 0) {
          askMoveAfterOrganize.value = true
          await previewMove()
        }
      } finally {
        executing.value = false
      }
    }

    // ===== 合并已有目录 =====
    async function chooseMergeDir() {
      const selected = await open({ directory: true, multiple: false })
      if (selected === null) return
      setMergeDir(typeof selected === 'string' ? selected : selected[0] ?? '')
      await previewMerge()
    }

    async function previewMerge() {
      if (mergeDir.value.trim() === '') {
        message.warning('请先选择要预览合并的目录')
        return
      }
      loading.value = true
      try {
        const result = await commands.previewMergeLibrary(mergeDir.value.trim())
        if (result.status === 'error') {
          message.error(`生成合并预览失败：${result.error.err_message}`)
          return
        }
        mergePreview.value = result.data
        selectedGroups.value = [...result.data.groups]
      } finally {
        loading.value = false
      }
    }

    function toggleGroup(group: MergeGroup, checked: boolean) {
      if (checked) {
        selectedGroups.value = [...selectedGroups.value, group]
      } else {
        selectedGroups.value = selectedGroups.value.filter((g) => g.canonical !== group.canonical)
      }
    }

    async function executeMerge() {
      if (selectedGroups.value.length === 0) {
        message.warning('请勾选要合并的作者组')
        return
      }
      executing.value = true
      try {
        const result = await commands.executeMergeLibrary(mergeDir.value.trim(), selectedGroups.value)
        if (result.status === 'error') {
          message.error(`合并失败：${result.error.err_message}`)
          return
        }
        const r = result.data
        message.success(`合并完成：${r.mergedDirs} 个目录，移动 ${r.movedItems} 项${r.overwrittenItems ? `，${r.overwrittenItems} 项同名覆盖` : ''}`)
        if (r.failed.length > 0) message.warning(`有 ${r.failed.length} 项失败：${r.failed[0]}`)
        // 合并完成后询问是否立刻同步数据库
        pendingSync.value = true
        await previewMerge()
        await refreshPreview()
      } finally {
        executing.value = false
      }
    }

    // ===== 移动到漫画库 =====
    async function chooseLibraryDir() {
      const selected = await open({ directory: true, multiple: false })
      if (selected === null) return
      libraryDir.value = typeof selected === 'string' ? selected : selected[0] ?? ''
      remember()
      await previewMove()
    }

    async function chooseCoverDir() {
      const selected = await open({ directory: true, multiple: false })
      if (selected === null) return
      coverDir.value = typeof selected === 'string' ? selected : selected[0] ?? ''
      remember()
    }

    async function chooseMetadata() {
      const selected = await open({
        multiple: false,
        filters: [{ name: 'SQLite 数据库', extensions: ['sqlite', 'db', 'db3', 'sqlite3'] }],
      })
      if (selected === null) return
      metadataDbPath.value = typeof selected === 'string' ? selected : selected[0] ?? ''
      remember()
    }

    async function previewTagFixes() {
      if (dbPath.value.trim() === '' || metadataDbPath.value.trim() === '') {
        message.warning('请先填写上面的数据库文件和元数据库 metadata.sqlite 路径')
        return
      }
      loading.value = true
      try {
        const result = await commands.previewMetadataTagFix(dbPath.value.trim(), metadataDbPath.value.trim())
        if (result.status === 'error') {
          message.error(`预览标签补全失败：${result.error.err_message}`)
          return
        }
        tagFixes.value = result.data
        if (result.data.length === 0) message.info('没有需要补全的记录（元数据库里没有空标签但有源标签的漫画）')
      } finally {
        loading.value = false
      }
    }

    async function applyTagFixes() {
      const fixes = tagFixes.value ?? []
      if (fixes.length === 0) {
        message.warning('没有需要补全的记录')
        return
      }
      executing.value = true
      try {
        const result = await commands.applyMetadataTagFix(metadataDbPath.value.trim(), fixes)
        if (result.status === 'error') {
          message.error(`补全标签失败：${result.error.err_message}`)
          return
        }
        const r = result.data
        message.success(`已补全 ${r.updated} 条标签，备份在 ${r.backupPath}；重启 ehem 后可见`)
        if (r.failed.length > 0) message.warning(`有 ${r.failed.length} 项失败：${r.failed[0]}`)
        await previewTagFixes()
      } finally {
        executing.value = false
      }
    }

    // ===== 扫描库内无标签漫画并写入标签 =====
    async function previewLibraryTags() {
      if (dbPath.value.trim() === '') {
        message.warning('请先填写上面的数据库文件')
        return
      }
      loading.value = true
      try {
        const result = await commands.previewLibraryTags(dbPath.value.trim())
        if (result.status === 'error') {
          message.error(`扫描库内标签失败：${result.error.err_message}`)
          return
        }
        libraryTagPreview.value = result.data
        if (result.data.fixes.length === 0) {
          message.info('没有找到「无标签、但目录里有标签来源」的漫画')
        }
      } finally {
        loading.value = false
      }
    }

    async function applyLibraryTags() {
      const fixes = libraryTagPreview.value?.fixes ?? []
      if (fixes.length === 0) {
        message.warning('没有可写入的标签')
        return
      }
      executing.value = true
      try {
        const result = await commands.applyLibraryTags(
          dbPath.value.trim(),
          metadataDbPath.value.trim(),
          fixes,
        )
        if (result.status === 'error') {
          message.error(`写入标签失败：${result.error.err_message}`)
          return
        }
        const r = result.data
        message.success(
          `写入完成：database ${r.dbUpdated} 条，metadata ${r.metadataUpdated} 条，` +
            `备份 ${r.backupPath}` +
            (r.metadataBackupPath ? `；元数据备份 ${r.metadataBackupPath}` : ''),
        )
        if (r.failed.length > 0) message.warning(`有 ${r.failed.length} 项提示：${r.failed[0]}`)
        await previewLibraryTags()
        if (dbPath.value.trim() !== '') await previewDb()
      } finally {
        executing.value = false
      }
    }

    async function previewMove() {
      if (libraryDir.value.trim() === '') {
        message.warning('请先选择漫画库目录')
        return
      }
      loading.value = true
      try {
        const result = await commands.previewLibraryMove()
        if (result.status === 'error') {
          message.error(`生成移动预览失败：${result.error.err_message}`)
          return
        }
        movePreview.value = result.data
        decisions.value = result.data.plans.map((p) => ({
          srcPath: p.srcPath,
          selected: true,
          policy: 'skip',
        }))
      } finally {
        loading.value = false
      }
    }

    function setDecision(srcPath: string, patch: Partial<ComicMoveDecision>) {
      decisions.value = decisions.value.map((d) =>
        d.srcPath === srcPath ? { ...d, ...patch } : d,
      )
    }

    /**
     * 执行前逐个询问冲突（同作者同名）作品：确认=覆盖，跳过=不移动。
     * 用户在某个弹窗勾选「不再询问」并确认后，本次剩余冲突全部按覆盖处理。
     * 返回是否继续执行（取消则 false）。
     */
    async function confirmConflicts(selected: ComicMoveDecision[]): Promise<boolean> {
      const conflictPaths = new Set(
        movePreview.value?.plans.filter((p) => p.conflict).map((p) => p.srcPath) ?? [],
      )
      const conflicts = selected.filter((d) => conflictPaths.has(d.srcPath))
      if (conflicts.length === 0) return true

      // 每个弹窗独立的「不再询问」勾选；一旦确认覆盖并勾选，剩余全部覆盖
      let overwriteAll = false
      for (const decision of conflicts) {
        const plan = movePreview.value?.plans.find((p) => p.srcPath === decision.srcPath)
        const label = `${plan?.author ?? ''} / ${plan?.name ?? decision.srcPath}`
        if (overwriteAll) {
          decision.policy = 'overwrite'
          continue
        }

        const answer = await new Promise<'overwrite' | 'skip' | 'abort' | 'overwrite-all'>((resolve) => {
          const dontAsk = ref(false)
          dialog.warning({
            title: '发现同名作品',
            content: () => [
              h('div', { class: 'text-sm' }, `《${label}》在漫画库中已存在同名作品。`),
              h('div', { class: 'text-xs text-gray mt-1' }, '确认将覆盖旧作品（不产生 (1) 重复）；跳过则不移动。'),
              h(
                NCheckbox,
                {
                  class: 'mt-2',
                  checked: dontAsk.value,
                  'onUpdate:checked': (v: boolean) => { dontAsk.value = v },
                },
                { default: () => '不再询问，本次所有冲突全部覆盖' },
              ),
            ],
            positiveText: '确认覆盖',
            negativeText: '跳过这部',
            maskClosable: false,
            closable: true,
            onPositiveClick: () => resolve(dontAsk.value ? 'overwrite-all' : 'overwrite'),
            onNegativeClick: () => resolve('skip'),
            onClose: () => resolve('abort'),
            onEsc: () => resolve('abort'),
          })
        })

        if (answer === 'abort') return false
        if (answer === 'overwrite-all') {
          overwriteAll = true
          decision.policy = 'overwrite'
        } else if (answer === 'overwrite') {
          decision.policy = 'overwrite'
        } else {
          decision.policy = 'skip'
        }
      }
      return true
    }

    async function executeMove() {
      const selected = decisions.value.filter((d) => d.selected)
      if (selected.length === 0) {
        message.warning('请勾选要移动的漫画')
        return
      }
      if (dbPath.value.trim() === '' || coverDir.value.trim() === '') {
        message.warning('请先选择数据库文件和封面目录')
        return
      }
      // 冲突逐个询问；用户取消则整个移动中止
      if (!(await confirmConflicts(selected))) {
        message.info('已取消移动')
        return
      }
      executing.value = true
      try {
        const result = await commands.executeLibraryMove(
          selected,
          dbPath.value.trim(),
          coverDir.value.trim(),
          metadataDbPath.value.trim(),
        )
        if (result.status === 'error') {
          message.error(`移动失败：${result.error.err_message}`)
          return
        }
        const r = result.data
        message.success(
          `移动完成：${r.moved} 部，写入数据库 ${r.dbInserted} 条（已存在 ${r.dbExisted}），` +
            `同步标签 ${r.metadataUpdated} 条，备份 ${r.backupPath}` +
            (r.metadataBackupPath ? `；元数据备份 ${r.metadataBackupPath}` : ''),
        )
        if (r.metadataUpdated === 0 && r.dbInserted > 0 && !metadataDbPath.value.trim()) {
          message.warning('未填元数据库路径，ehem 界面可能看不到新标签，请在下方填写 metadata.sqlite')
        }
        if (r.failed.length > 0) message.warning(`有 ${r.failed.length} 项失败：${r.failed[0]}`)
        askMoveAfterOrganize.value = false
        await previewMove()
        await refreshPreview()
        if (dbPath.value.trim() !== '') await previewDb()
      } finally {
        executing.value = false
      }
    }

    // ===== 同步数据库 =====
    async function chooseDb() {
      const selected = await open({
        multiple: false,
        filters: [{ name: 'SQLite 数据库', extensions: ['sqlite', 'db', 'db3', 'sqlite3'] }],
      })
      if (selected === null) return
      setDbPath(typeof selected === 'string' ? selected : selected[0] ?? '')
      await previewDb()
    }

    async function previewDb() {
      if (dbPath.value.trim() === '') {
        message.warning('请先选择数据库文件')
        return
      }
      loading.value = true
      try {
        const result = await commands.previewDbSync(dbPath.value.trim())
        if (result.status === 'error') {
          message.error(`预览数据库同步失败：${result.error.err_message}`)
          return
        }
        dbPreview.value = result.data
      } finally {
        loading.value = false
      }
    }

    async function applyDb() {
      const changes = dbPreview.value?.changes ?? []
      if (changes.length === 0) {
        message.info('没有需要同步的记录')
        return
      }
      executing.value = true
      try {
        const result = await commands.applyDbSync(dbPath.value.trim(), changes)
        if (result.status === 'error') {
          message.error(`同步数据库失败：${result.error.err_message}`)
          return
        }
        message.success(`已同步 ${result.data.updated} 条记录，备份在 ${result.data.backupPath}`)
        pendingSync.value = false
        await previewDb()
      } finally {
        executing.value = false
      }
    }

    onMounted(() => {
      void loadMap()
    })

    return () => (
      <NModal show={props.showing} onUpdate:show={(value) => emit('update:showing', value)}>
        <NDialog
          class="w-240! max-h-90vh!"
          showIcon={false}
          title="整理与同步"
          positiveText="执行整理"
          negativeText="关闭"
          onPositiveClick={execute}
          onNegativeClick={() => emit('update:showing', false)}
          onClose={() => emit('update:showing', false)}>
          {{
            default: () => (
              <NSpin show={loading.value} class="w-full">
                <div class="flex flex-col gap-2 text-left max-h-70vh overflow-auto pr-1">
                  <NAlert type="info" bordered>
                    四个功能：① 整理下载目录；② 合并已有作者目录；③ 同步数据库路径；④ 移动到漫画库并入库+标签。所有路径自动记住。
                  </NAlert>

                  {/* ===== 一、一键整理下载目录 ===== */}
                  <NDivider class="my-1" />
                  <div class="font-bold">① 一键整理下载目录</div>
                  <NAlert type="info" bordered>
                    在下载目录内建 <NText code>[作者]</NText> 文件夹并移入漫画，作者名按映射表归一，噪音标签自动清理。
                  </NAlert>
                  <div class="text-xs font-bold">参考库目录（扫描作者名映射）</div>
                  <NInputGroup>
                    <NInput
                      value={sourceDir.value}
                      onUpdate:value={(v) => { sourceDir.value = v; remember() }}
                      placeholder="作者库目录，如 G:\xj\manga\新建文件夹"
                    />
                    <NButton onClick={rescan} loading={loading.value}>重新扫描</NButton>
                  </NInputGroup>
                  <div class="text-xs text-gray">
                    映射 {authorMap.value?.mappings.length ?? 0} 条 · 多名字作者 {authorMap.value?.ambiguities.length ?? 0} 组
                  </div>

                  {authorMap.value && authorMap.value.ambiguities.length > 0 && (
                    <div class="flex flex-col gap-1">
                      <div class="text-xs font-bold">作者多名字（默认合并，可改成只用主名或选某一个）</div>
                      {authorMap.value.ambiguities.map((amb) => (
                        <div class="flex items-center gap-2 flex-wrap">
                          <span class="w-40 shrink-0" title={amb.aliases.join('、')}>{amb.base}</span>
                          <NSelect
                            class="flex-1 min-w-60"
                            value={amb.resolved}
                            options={amb.options}
                            onUpdate:value={(v: string) => resolve(amb.base, v)}
                          />
                        </div>
                      ))}
                    </div>
                  )}

                  <div class="text-xs font-bold">整理预览（{organizeItems.value.length} 项）</div>
                  {organizeItems.value.length > 0 ? (
                    <div class="flex flex-col gap-0.5 text-xs max-h-40 overflow-auto">
                      {organizeItems.value.map((item) => (
                        <div class="flex gap-2 items-center">
                          <span class="truncate flex-1" title={item.name}>{item.name}</span>
                          <span class="text-gray">→</span>
                          <span class="font-bold">{item.targetDir}</span>
                        </div>
                      ))}
                    </div>
                  ) : (
                    <div class="text-gray text-sm">没有可整理的条目</div>
                  )}

                  {/* ===== 疑似 cos 归类确认 ===== */}
                  {organizeItems.value.some((i) => i.likelyCos) && (
                    <div class="flex flex-col gap-1 rounded border border-orange-5/40 bg-orange-5/8 p-2">
                      <div class="flex items-center gap-2 flex-wrap">
                        <span class="text-xs font-bold text-orange-6">
                          疑似 cos（{organizeItems.value.filter((i) => i.likelyCos).length} 项）
                        </span>
                        <NButton size="tiny" onClick={() => setAllCos(true)}>全部归入 cos</NButton>
                        <NButton size="tiny" onClick={() => setAllCos(false)}>全部按作者</NButton>
                      </div>
                      <div class="text-10px text-gray">
                        形如「作者 - 作品名」的标题多半是 cos，默认按作者归类。确认后才会移到下载目录下的 <NText code>cos</NText> 文件夹。
                      </div>
                      {organizeItems.value.filter((i) => i.likelyCos).map((item) => (
                        <div class="flex items-center gap-2">
                          <NCheckbox
                            size="small"
                            checked={isCos(item)}
                            onUpdate:checked={(c: boolean) => setCos(item, c)}
                          />
                          <span class="truncate flex-1" title={item.name}>{item.name}</span>
                          <span class="text-gray">→ {item.targetDir}</span>
                        </div>
                      ))}
                    </div>
                  )}

                  {/* ===== 二、合并已有目录 ===== */}
                  <NDivider class="my-1" />
                  <div class="font-bold">② 合并已有作者目录</div>
                  <NAlert type="warning" bordered>
                    会<NText code>真实移动文件</NText>：把同作者的多个 <NText code>[作者]</NText> 目录合并成一个。建议先确认映射表（上面①）无误，且已备份数据库（下面③）。
                  </NAlert>
                  <div class="text-xs font-bold">作者库目录</div>
                  <NInputGroup>
                    <NInput
                      value={mergeDir.value}
                      onUpdate:value={(v) => setMergeDir(v)}
                      placeholder="已整理好的作者库目录"
                    />
                    <NButton onClick={chooseMergeDir}>选目录</NButton>
                    <NButton onClick={previewMerge} loading={loading.value}>预览</NButton>
                  </NInputGroup>
                  {mergePreview.value && (
                    <div class="flex flex-col gap-1 text-xs">
                      <div class="text-gray">
                        扫描 {mergePreview.value.authorDirCount} 个作者目录 · 需合并 {mergePreview.value.groups.length} 组
                      </div>
                      {mergePreview.value.groups.length > 0 ? (
                        <div class="flex flex-col gap-2 max-h-48 overflow-auto">
                          {mergePreview.value.groups.map((g) => (
                            <div class="flex flex-col gap-0.5 border-l-2 border-gray pl-2">
                              <div class="flex items-center gap-2">
                                <NCheckbox
                                  checked={selectedGroups.value.some((x) => x.canonical === g.canonical)}
                                  onUpdate:checked={(c: boolean) => toggleGroup(g, c)}
                                />
                                <span class="font-bold">{g.targetDir}</span>
                                <span class="text-gray">({g.sources.reduce((s, x) => s + x.itemCount, 0)} 项)</span>
                              </div>
                              {g.sources.map((s) => (
                                <div class="text-gray pl-6" title={s.name}>{s.name} · {s.itemCount} 项</div>
                              ))}
                            </div>
                          ))}
                        </div>
                      ) : (
                        <div class="text-gray">没有需要合并的目录</div>
                      )}
                      <div class="flex gap-2 items-center">
                        <NButton
                          type="warning"
                          size="small"
                          loading={executing.value}
                          onClick={executeMerge}
                          disabled={selectedGroups.value.length === 0}
                        >
                        执行合并（勾选的 {selectedGroups.value.length} 组）
                        </NButton>
                      </div>
                    </div>
                  )}

                  {/* ===== 三、同步数据库 ===== */}
                  <NDivider class="my-1" />
                  <div class="font-bold">③ 同步数据库（exhentai-manga-manager）</div>
                  {pendingSync.value && (
                    <NAlert type="warning" bordered>目录已合并，请同步数据库，否则库中路径会失效。</NAlert>
                  )}
                  <NAlert type="info" bordered>
                    按映射表把 <NText code>filepath</NText> 里的旧作者名换成规范名。<NText code>写入前会自动备份</NText>数据库；请先关闭 exhentai-manga-manager 避免占用。
                  </NAlert>
                  <div class="text-xs font-bold">数据库文件</div>
                  <NInputGroup>
                    <NInput
                      value={dbPath.value}
                      onUpdate:value={(v) => setDbPath(v)}
                      placeholder="如 D:\tool\exhentai-manga-manager-...\database.sqlite"
                    />
                    <NButton onClick={chooseDb}>选文件</NButton>
                    <NButton onClick={previewDb} loading={loading.value}>预览</NButton>
                  </NInputGroup>
                  {dbPreview.value && (
                    <div class="flex flex-col gap-1 text-xs">
                      <div class="text-gray">
                        共 {dbPreview.value.total} 条 · 需更新 {dbPreview.value.changes.length} 条 ·
                        已规范 {dbPreview.value.unchanged} · 非作者目录 {dbPreview.value.unmatched}
                      </div>
                      <div class="flex flex-col gap-0.5 max-h-40 overflow-auto">
                        {dbPreview.value.changes.map((c) => (
                          <div class="flex flex-col">
                            <span class="truncate" title={c.oldPath}>{c.oldPath.split(/[\\/]/).filter(Boolean).slice(-2).join('\\')}</span>
                            <span class="text-gray pl-2">→ {c.newPath.split(/[\\/]/).filter(Boolean).slice(-2).join('\\')}</span>
                          </div>
                        ))}
                      </div>
                      <div class="flex gap-2 items-center">
                        <NButton
                          type="primary"
                          size="small"
                          loading={executing.value}
                          onClick={applyDb}
                          disabled={dbPreview.value.changes.length === 0}
                        >
                        确认同步（自动备份）
                        </NButton>
                      </div>
                    </div>
                  )}

                  {/* ===== 扫描库内无标签漫画并补标签 ===== */}
                  <NDivider class="my-1" />
                  <div class="font-bold">③-补 扫描库内无标签漫画并写入标签</div>
                  <NAlert type="info" bordered>
                    扫描数据库里 <NText code>tags 为空</NText> 的漫画：若其目录内有{' '}
                    <NText code>ehem标签.json</NText> 或 <NText code>元数据.json</NText>，
                    就从该文件生成标签，写入 database 与 metadata 两个库（写入前自动备份，需先关闭 ehem）。
                  </NAlert>
                  <div class="flex gap-2 items-center">
                    <NButton size="small" onClick={previewLibraryTags} loading={loading.value}>
                      扫描无标签漫画
                    </NButton>
                  </div>
                  {libraryTagPreview.value && (
                    <div class="flex flex-col gap-1 text-xs">
                      <div class="text-gray">
                        库内无标签 {libraryTagPreview.value.emptyTotal} 部 · 有标签来源{' '}
                        {libraryTagPreview.value.fixes.length} 部 · 无来源{' '}
                        {libraryTagPreview.value.noSource} · 目录不存在{' '}
                        {libraryTagPreview.value.missingDir}
                      </div>
                      {libraryTagPreview.value.fixes.length > 0 ? (
                        <>
                          <div class="flex flex-col gap-0.5 max-h-40 overflow-auto">
                            {libraryTagPreview.value.fixes.map((f) => (
                              <div class="flex gap-2 items-center truncate" title={f.filepath}>
                                <span class="text-gray w-16 shrink-0">
                                  {f.source === 'ehemFile' ? '已建标签' : '元数据'}
                                </span>
                                <span class="truncate flex-1" title={f.title}>{f.title}</span>
                                <span class="text-gray">{f.tagCount} 标签</span>
                              </div>
                            ))}
                          </div>
                          <NAlert type="warning" bordered>
                            会按上表把这些标签写入两个数据库（自动备份）；需先关闭 ehem，完成后重启才显示。
                          </NAlert>
                          <div>
                            <NButton
                              type="warning"
                              size="small"
                              loading={executing.value}
                              onClick={applyLibraryTags}
                            >
                              确认写入 {libraryTagPreview.value.fixes.length} 部标签（自动备份）
                            </NButton>
                          </div>
                        </>
                      ) : (
                        <div class="text-gray">没有可补标签的漫画</div>
                      )}
                    </div>
                  )}

                  {/* ===== 四、移动到漫画库 ===== */}
                  <NDivider class="my-1" />
                  <div class="font-bold">④ 移动到漫画库并入库</div>
                  {askMoveAfterOrganize.value && (
                    <NAlert type="success" bordered>
                      整理完成！可在下方把整理好的漫画移动到漫画库，并写入数据库、同步标签。
                    </NAlert>
                  )}
                  <NAlert type="info" bordered>
                    把下载目录里 <NText code>[作者]/漫画</NText> 移动到漫画库（exhentai 的 library），成功后写入 database.sqlite
                    （封面/hash/标签），并按 hash 把标签同步到 <NText code>metadata.sqlite</NText>——ehem 界面读标签就靠后者。
                    标签来自元数据.json 经反查表匹配；写入前自动备份两个数据库。
                  </NAlert>
                  <div class="text-xs font-bold">漫画库目录（exhentai 的 library）</div>
                  <NInputGroup>
                    <NInput
                      value={libraryDir.value}
                      onUpdate:value={(v) => { libraryDir.value = v; remember() }}
                      placeholder="如 G:\xj\manga\新建文件夹"
                    />
                    <NButton onClick={chooseLibraryDir}>选目录</NButton>
                    <NButton onClick={previewMove} loading={loading.value}>预览</NButton>
                  </NInputGroup>
                  <div class="text-xs font-bold">封面目录（exhentai 的 cover）</div>
                  <NInputGroup>
                    <NInput
                      value={coverDir.value}
                      onUpdate:value={(v) => { coverDir.value = v; remember() }}
                      placeholder="如 D:\tool\exhentai-manga-manager-...\cover"
                    />
                    <NButton onClick={chooseCoverDir}>选目录</NButton>
                  </NInputGroup>
                  <div class="text-xs font-bold">元数据库 metadata.sqlite（ehem 界面读标签就靠它）</div>
                  <NAlert type="warning" bordered>
                    ehem 界面显示的标签存在这个文件里（不是上面的 database.sqlite）。路径取自 ehem 的
                    <NText code>setting.json</NText> 里的 <NText code>metadataPath</NText> 目录下的
                    <NText code>metadata.sqlite</NText>（如 <NText code>G:\xj\manga\res\metadata.sqlite</NText>）。
                    安装目录里那个 metadata.sqlite 通常是空模板，别选错。入库时按 hash 更新标签并自动备份。
                  </NAlert>
                  <NInputGroup>
                    <NInput
                      value={metadataDbPath.value}
                      onUpdate:value={(v) => { metadataDbPath.value = v; remember() }}
                      placeholder="如 G:\xj\manga\res\metadata.sqlite"
                    />
                    <NButton onClick={chooseMetadata}>选文件</NButton>
                  </NInputGroup>
                  <div class="flex gap-2 items-center">
                    <NButton size="small" onClick={previewTagFixes} loading={loading.value}>
                      预览补全已入库标签
                    </NButton>
                  </div>
                  {tagFixes.value && tagFixes.value.length > 0 && (
                    <div class="flex flex-col gap-1 text-xs rounded border border-orange-5/40 bg-orange-5/8 p-2">
                      <div class="text-orange-6 font-bold">
                        有 {tagFixes.value.length} 部已入库漫画：database 里有标签，ehem 界面读的元数据库里却是空的
                      </div>
                      <div class="flex flex-col gap-0.5 max-h-32 overflow-auto">
                        {tagFixes.value.slice(0, 30).map((f) => (
                          <div class="truncate" title={f.title}>· {f.title}</div>
                        ))}
                        {tagFixes.value.length > 30 && (
                          <div class="text-gray">……还有 {tagFixes.value.length - 30} 部</div>
                        )}
                      </div>
                      <NAlert type="warning" bordered>
                        会按 hash 把这些标签补写进 metadata.sqlite 并把状态改成 tagged，执行前自动备份；需先关闭 ehem，完成后重启才显示。
                      </NAlert>
                      <div>
                        <NButton
                          type="warning"
                          size="small"
                          loading={executing.value}
                          onClick={applyTagFixes}
                        >
                          确认补全 {tagFixes.value.length} 条标签（自动备份）
                        </NButton>
                      </div>
                    </div>
                  )}

                  {movePreview.value && (
                    <div class="flex flex-col gap-1 text-xs">
                      <div class="text-gray">
                        扫描 {movePreview.value.authorCount} 个作者目录 · {movePreview.value.plans.length} 部漫画 · 冲突 {movePreview.value.conflictCount} 部
                      </div>
                      {movePreview.value.conflictCount > 0 && (
                        <div class="flex items-center bg-orange-5/10 p-1 rounded">
                          <span class="text-orange-6 text-10px">
                            冲突的 {movePreview.value.conflictCount} 部将在点击「移动并入库」时逐个询问：确认覆盖 / 跳过，可勾选「不再询问，本次全部覆盖」。
                          </span>
                        </div>
                      )}
                      {movePreview.value.plans.length > 0 ? (
                        <div class="flex flex-col gap-2 max-h-56 overflow-auto">
                          {movePreview.value.plans.map((p) => {
                            const d = decisions.value.find((x) => x.srcPath === p.srcPath)
                            return (
                              <div class="flex flex-col gap-0.5 border-l-2 border-gray pl-2">
                                <div class="flex items-center gap-2 flex-wrap">
                                  <NCheckbox
                                    checked={d?.selected ?? false}
                                    onUpdate:checked={(c: boolean) => setDecision(p.srcPath, { selected: c })}
                                  />
                                  <span class="font-bold">{p.author}</span>
                                  <span class="truncate flex-1" title={p.title}>{p.name}</span>
                                  <span class="text-gray">{p.imageCount} 图</span>
                                  {p.conflict && <span class="text-orange-5">冲突</span>}
                                </div>
                                <div class="pl-6 flex items-center gap-2">
                                  <span class="text-gray truncate flex-1" title={p.dstPath}>→ {p.dstPath}</span>
                                </div>
                                {p.tags.length > 0 && (
                                  <div class="pl-6 text-gray truncate" title={p.tags.join('、')}>标签：{p.tags.join('、')}</div>
                                )}
                              </div>
                            )
                          })}
                        </div>
                      ) : (
                        <div class="text-gray">下载目录里没有已整理好的漫画（[作者]/漫画 结构）</div>
                      )}
                      <div class="flex gap-2 items-center">
                        <NButton
                          type="primary"
                          size="small"
                          loading={executing.value}
                          onClick={executeMove}
                          disabled={decisions.value.filter((d) => d.selected).length === 0}
                        >
                        移动并入库（勾选的 {decisions.value.filter((d) => d.selected).length} 部）
                        </NButton>
                      </div>
                    </div>
                  )}
                </div>
              </NSpin>
            ),
          }}
        </NDialog>
      </NModal>
    )
  },
})

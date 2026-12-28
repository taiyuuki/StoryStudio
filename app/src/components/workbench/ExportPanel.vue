<script setup lang="ts">
import { computed, reactive, ref } from 'vue'
import { open, save } from '@tauri-apps/plugin-dialog'
import { ElMessage } from 'element-plus'
import { revealItemInDir } from '@tauri-apps/plugin-opener'
import { api } from '@/api/backend'
import { useWorkspaceStore } from '@/stores/workspace'

const store = useWorkspaceStore()

type ExportFmt = 'html' | 'markdown' | 'txt'

const formats: { value: ExportFmt; label: string; icon: string }[] = [
    { value: 'markdown', label: 'Markdown', icon: 'fa-brands fa-markdown' },
    { value: 'txt', label: '纯文本', icon: 'fa-solid fa-file-lines' },
    { value: 'html', label: 'HTML', icon: 'fa-brands fa-html5' },
]

const fmt = ref<ExportFmt>('markdown')
const isTxt = computed(() => fmt.value === 'txt')
const isHtml = computed(() => fmt.value === 'html')

const opts = reactive({
    includeAppendix:  false,
    sceneTitles:      false,
    chapterNumbering: false,
    paragraphIndent:  true,
})

const busy = ref(false)
const lastExported = ref('')

/** 各格式「导出整本」的保存对话框配置；按点击时的快照格式取用，与后端回执的 filename 搭配 */
const WHOLE_DIALOGS: Record<ExportFmt, { title: string; filters: { name: string; extensions: string[] }[] }> = {
    markdown: { title: '导出整本 Markdown', filters: [{ name: 'Markdown', extensions: ['md'] }] },
    txt:      { title: '导出整本 TXT', filters: [{ name: '纯文本', extensions: ['txt'] }] },
    html:     { title: '导出整本 HTML', filters: [{ name: 'HTML 网页', extensions: ['html'] }] },
}

/** 点击导出瞬间的一次性快照：导出全程只用点击时的格式 / 项目与选项，
 *  避免进行中切换格式 / 项目造成「内容与对话框标题 / 过滤器错配」 */
function snapshotOptions() {
    return {
        fmt:              fmt.value,
        root:             store.root,
        includeAppendix:  opts.includeAppendix,
        sceneTitles:      opts.sceneTitles,
        chapterNumbering: opts.chapterNumbering,
        paragraphIndent:  opts.paragraphIndent,
    }
}

async function exportWhole() {
    if (busy.value) return // 进行中不重入（按钮禁用之外再兜一层，防任何途径的重复触发）
    if (!store.root) return
    const s = snapshotOptions()
    busy.value = true
    try {
        const output = s.fmt === 'txt'
            ? await api.exportTxt(
                s.root,
                s.includeAppendix,
                s.sceneTitles,
                s.chapterNumbering,
                s.paragraphIndent,
            )
            : s.fmt === 'html'
                ? await api.exportHtml(
                    s.root,
                    s.includeAppendix,
                    s.sceneTitles,
                    s.chapterNumbering,
                )
                : await api.exportMarkdown(
                    s.root,
                    s.includeAppendix,
                    s.sceneTitles,
                    s.chapterNumbering,
                )
        const dialog = WHOLE_DIALOGS[s.fmt]
        const path = await save({
            title:       dialog.title,
            defaultPath: output.filename,
            filters:     dialog.filters,
        })
        if (!path) return
        await api.writeTextFile(path, output.content)
        lastExported.value = path
        ElMessage.success('整本导出完成')
    }
    catch(err) {
        ElMessage.error((err as Error).message)
    }
    finally {
        busy.value = false
    }
}

async function exportByChapter() {

    // HTML 本轮为单文件整本导出，不支持按章（按钮已禁用，此处兜底防误触发）
    if (busy.value || isHtml.value) return
    if (!store.root) return
    const s = snapshotOptions()
    busy.value = true
    try {
        const files = s.fmt === 'txt'
            ? await api.exportChaptersTxt(
                s.root,
                s.includeAppendix,
                s.sceneTitles,
                s.chapterNumbering,
                s.paragraphIndent,
            )
            : await api.exportChapters(
                s.root,
                s.includeAppendix,
                s.sceneTitles,
                s.chapterNumbering,
            )
        if (files.length === 0) {
            ElMessage.warning('还没有可导出的内容')

            return
        }
        const dir = await open({
            directory: true,
            title:     `选择保存位置（将导出 ${files.length} 个章节文件）`,
        })
        if (typeof dir !== 'string' || !dir) return
        for (const f of files) {
            await api.writeTextFile(`${dir}/${f.filename}`, f.content)
        }
        lastExported.value = `${dir}/${files[files.length - 1].filename}`
        ElMessage.success(`已导出 ${files.length} 个章节文件`)
    }
    catch(err) {
        ElMessage.error((err as Error).message)
    }
    finally {
        busy.value = false
    }
}

async function revealLast() {
    if (!lastExported.value) return
    try {
        await revealItemInDir(lastExported.value)
    }
    catch {
        ElMessage.warning('无法打开文件位置')
    }
}
</script>

<template>
  <div class="export-panel">
    <div class="ep-format">
      <button
        v-for="f in formats"
        :key="f.value"
        class="ef-item"
        :class="{ 'is-active': fmt === f.value }"
        :data-fmt="f.value"
        :disabled="busy"
        @click="fmt = f.value"
      >
        <i :class="f.icon" />
        {{ f.label }}
      </button>
    </div>

    <div
      class="ep-option"
      data-opt="includeAppendix"
    >
      <span class="eo-label">文末附角色一览</span>
      <ElSwitch v-model="opts.includeAppendix" />
    </div>
    <div
      class="ep-option"
      data-opt="sceneTitles"
    >
      <span class="eo-label">场景标题</span>
      <ElSwitch v-model="opts.sceneTitles" />
    </div>
    <div
      class="ep-option"
      data-opt="chapterNumbering"
    >
      <span class="eo-label">章节编号</span>
      <ElSwitch v-model="opts.chapterNumbering" />
    </div>
    <div
      v-if="isTxt"
      class="ep-option"
      data-opt="paragraphIndent"
    >
      <span class="eo-label">段首缩进</span>
      <ElSwitch v-model="opts.paragraphIndent" />
    </div>

    <div class="ep-actions">
      <div class="ep-row">
        <button
          class="ink-btn ink-btn--primary"
          data-action="export-whole"
          :disabled="busy"
          @click="exportWhole"
        >
          <i :class="busy ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-book'" />
          导出整本
        </button>
        <HelpTip label="关于导出内容的说明">
          <p>导出读取的是<b>磁盘上已保存</b>的内容；编辑器里尚未自动保存（约 0.8 秒防抖）的修改不会包含在导出结果中。</p>
        </HelpTip>
        <HelpTip
          v-if="isHtml"
          label="关于 HTML 导出的说明"
          placement="top-end"
        >
          <p>整本小说导出为<b>单个 HTML 文件</b>：含目录与内嵌样式，可离线阅读；用浏览器打开即可，也能打印或另存为 PDF。</p>
          <p>本轮暂不支持按章导出。</p>
        </HelpTip>
      </div>
      <button
        class="ink-btn"
        style="width: 100%"
        data-action="export-chapter"
        :disabled="busy || isHtml"
        @click="exportByChapter"
      >
        <i class="fa-solid fa-layer-group" />
        按章导出
      </button>
      <p
        v-if="isHtml"
        class="ep-chapter-note"
      >
        HTML 为单文件整本导出，暂不支持按章导出。
      </p>
    </div>

    <div
      v-if="lastExported"
      class="ep-last"
      @click="revealLast"
    >
      <i class="fa-solid fa-folder-open" />
      <span>{{ lastExported }}</span>
    </div>
  </div>
</template>

<style scoped lang="scss">
.export-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.ep-format {
  display: flex;
  gap: 6px;

  /* 最窄右栏（300px）下三个按钮可单行放下；极端字体宽度时兜底换行而不是溢出 */
  flex-wrap: wrap;
}

.ef-item {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 7px;
  padding: 8px 0;
  border-radius: 10px;
  border: 1px solid var(--divider);
  background: var(--surface-1);
  font-size: 12px;
  color: var(--ink-muted);
  cursor: pointer;
  white-space: nowrap;
  transition:
    color 0.2s,
    border-color 0.2s,
    background 0.2s;

  &:hover {
    color: var(--ink-main);
  }

  &.is-active {
    border-color: var(--ink-accent);
    color: var(--ink-accent);
    background: var(--surface-2);
  }

  &:disabled {
    cursor: not-allowed;
    opacity: 0.55;
  }
}

.ep-option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 10px;
  border: 1px solid var(--divider);
  background: var(--surface-1);
}

.eo-label {
  font-size: 13px;
  color: var(--ink-main);
}

.ep-actions {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 4px;
}

.ep-row {
  display: flex;
  align-items: center;
  gap: 6px;

  > button {
    flex: 1;
    min-width: 0;
  }
}

.ep-chapter-note {
  margin: 0;
  font-size: 11px;
  color: var(--ink-muted);
}

.ep-last {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--surface-2);
  font-size: 11px;
  color: var(--ink-muted);
  cursor: pointer;
  transition: color 0.2s;

  span {
    flex: 1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    direction: rtl;
    text-align: left;
  }

  &:hover {
    color: var(--ink-accent);
  }
}
</style>

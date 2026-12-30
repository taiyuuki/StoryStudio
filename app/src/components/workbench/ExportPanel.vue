<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { open, save } from '@tauri-apps/plugin-dialog'
import { ElMessage } from 'element-plus'
import { revealItemInDir } from '@tauri-apps/plugin-opener'
import { api } from '@/api/backend'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'

const store = useWorkspaceStore()
const review = useReviewStore()
const ui = useUiStore()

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

// ── 导出前检查（只提醒不拦截）───────────────────────────
// 与诊断面板同一份 compileResult / errorCount / warningCount 口径；
// 不自建数据，重查走工作台现有的 runCompile（诊断面板 / 时间线同步刷新）。

/** 四态：未检查 / 检查失败 / 有问题 / 干净 */
type CheckKind = 'clean' | 'failed' | 'issues' | 'unchecked'

const check = computed<{ kind: CheckKind, errors: number, warnings: number }>(() => {
    if (!store.compileResult) return { kind: 'unchecked', errors: 0, warnings: 0 }
    if (!store.compileResult.ok) return { kind: 'failed', errors: 0, warnings: 0 }

    return {
        kind:     store.errorCount > 0 || store.warningCount > 0 ? 'issues' : 'clean',
        errors:   store.errorCount,
        warnings: store.warningCount,
    }
})

const statusText = computed(() => {
    const c = check.value
    if (c.kind === 'unchecked') return '尚未检查'
    if (c.kind === 'failed') return '检查失败'
    if (c.kind === 'clean') return '未发现问题'

    return `错误 ${c.errors} · 警告 ${c.warnings}`
})

/** 检查按钮：只有未检查 / 失败两态需要主动发起 */
const checkButtonLabel = computed(() =>
    check.value.kind === 'unchecked' ? '检查' : check.value.kind === 'failed' ? '重查' : '')

const compiling = ref(false)

async function runCheck(): Promise<void> {
    if (compiling.value) return
    compiling.value = true
    try {
        await store.runCompile()
    }
    finally {
        compiling.value = false
    }
}

/** 打开审稿工作台并设好「只看错误与警告」的筛选（工作台本体由审稿任务提供） */
function openReview(): void {
    review.focusErrorsAndWarnings()
    ui.reviewOpen = true
}

/** 有检查通过的未解决 Error 时的导出拦截：只在点击导出的那一刻记下被拦的方式
 *  （内联提示可见 ⇔ pending 非空），不常驻——切格式 / 切项目 / 错误数变化都收起，
 *  避免挂着过期文案。记下方式而不是只记布尔：确认时执行的是被拦下的那一种导出 */
const pending = ref<'chapter' | 'whole' | null>(null)

watch([fmt, () => store.errorCount, () => store.root], () => {
    pending.value = null
})

/** true = 本次点击被提示拦下（不导出，且记住是哪种方式）；提示已显示时再点任一
 *  导出按钮视作确认放行——放行的是本次所点按钮的方式（由调用方各自发起） */
function gateExport(mode: 'chapter' | 'whole'): boolean {
    if (store.compileResult?.ok && store.errorCount > 0 && pending.value === null) {
        pending.value = mode

        return true
    }
    pending.value = null

    return false
}

function dismissToReview(): void {
    pending.value = null
    openReview()
}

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

/** 点「导出整本」：先过错误提醒闸，被拦下则只展示提示，未拦下才真正开始导出 */
function exportWhole(): void {
    if (busy.value) return // 进行中不重入（按钮禁用之外再兜一层，防任何途径的重复触发）
    if (!store.root) return
    if (gateExport('whole')) return // 有未解决 Error：先展示提醒，不导出
    void startWholeExport()
}

/** 实际的整本导出流程：不过闸（「仍要导出」也走这里，确认后不再二次确认） */
async function startWholeExport(): Promise<void> {
    if (busy.value) return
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

/** 点「按章导出」：与整本同一提醒闸；HTML 不支持按章（按钮已禁用，此处兜底防误触发） */
function exportByChapter(): void {
    if (busy.value || isHtml.value) return
    if (!store.root) return
    if (gateExport('chapter')) return // 与整本导出同一提醒口径
    void startChapterExport()
}

/** 实际的按章导出流程：不过闸（「仍要导出」也走这里，确认后不再二次确认） */
async function startChapterExport(): Promise<void> {
    if (busy.value) return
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

/** 「仍要导出」：执行被拦下时记录的方式（直接走不过闸的导出流程）；发起前同步
 *  清空 pending——提示立即消失，确认后也不会出现第二次确认 */
function confirmExport(): void {
    const mode = pending.value
    pending.value = null
    if (mode === 'whole') void startWholeExport()
    else if (mode === 'chapter') void startChapterExport()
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

    <div
      class="ep-check"
      data-check="block"
    >
      <div class="ec-head">
        <span class="ec-label">导出前检查</span>
        <HelpTip label="关于导出前检查">
          <p>导出前检查只提醒不拦截；Error 级问题不会被忽略。</p>
          <p>「检查」跑的就是工作台当前的全文检查（诊断面板同一份结果）。</p>
        </HelpTip>
      </div>
      <div
        class="ec-row"
        data-check="status"
      >
        <span
          class="ec-status"
          :data-status="check.kind"
        >{{ statusText }}</span>
        <span class="ec-actions">
          <button
            v-if="checkButtonLabel"
            class="ink-btn ink-btn--sm"
            data-action="run-check"
            :disabled="compiling"
            @click="runCheck"
          >
            <i :class="compiling ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-rotate'" />
            {{ checkButtonLabel }}
          </button>
          <button
            class="ink-btn ink-btn--sm"
            data-action="open-review"
            @click="openReview"
          >
            <i class="fa-solid fa-magnifying-glass-chart" />
            审稿
          </button>
        </span>
      </div>
    </div>

    <div class="ep-actions">
      <div
        v-if="pending"
        class="ep-error-warn"
        data-action="error-warn"
      >
        <div class="ew-text">
          <i class="fa-solid fa-triangle-exclamation" />
          <span>当前有 {{ store.errorCount }} 个未解决的错误</span>
        </div>
        <div class="ew-actions">
          <button
            class="ink-btn ink-btn--sm"
            data-action="export-anyway"
            :disabled="busy"
            @click="confirmExport"
          >
            仍要导出
          </button>
          <button
            class="ink-btn ink-btn--sm"
            data-action="goto-review"
            @click="dismissToReview"
          >
            去审稿
          </button>
        </div>
      </div>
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
        :title="isHtml ? 'HTML 为单文件整本导出，暂不支持按章导出' : undefined"
        :disabled="busy || isHtml"
        @click="exportByChapter"
      >
        <i class="fa-solid fa-layer-group" />
        按章导出
      </button>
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

  &:not(:disabled):hover {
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

.ep-check {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 10px;
  border: 1px solid var(--divider);
  background: var(--surface-1);
}

.ec-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.ec-label {
  font-size: 13px;
  color: var(--ink-main);
}

.ec-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.ec-status {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  color: var(--ink-muted);

  &[data-status='clean'] {
    color: var(--ink-accent);
  }

  &[data-status='issues'] {
    color: var(--state-danger);
  }

  &[data-status='failed'] {
    color: var(--state-danger);
  }
}

.ec-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.ep-actions {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 4px;
}

.ep-error-warn {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 10px;
  border: 1px solid var(--state-danger);
  background: var(--surface-2);
  font-size: 12px;
  color: var(--state-danger);
}

.ew-text {
  display: flex;
  align-items: center;
  gap: 7px;
}

.ew-actions {
  display: flex;
  align-items: center;
  gap: 6px;

  > button {
    flex: 1;
  }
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

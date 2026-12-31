<script setup lang="ts">
import { computed, nextTick, ref, useTemplateRef, watch } from 'vue'
import FragmentBlock from './FragmentBlock.vue'
import DeletedFragmentsDialog from './DeletedFragmentsDialog.vue'
import SceneMetaPopover from './SceneMetaPopover.vue'
import AiWriteDialog from './AiWriteDialog.vue'
import AiCheckReportDialog from './AiCheckReportDialog.vue'
import { useAiCheck } from '@/composables/useAiCheck'
import { useWorkspaceStore } from '@/stores/workspace'
import { useUiStore } from '@/stores/ui'

const store = useWorkspaceStore()
const ui = useUiStore()

const scene = computed(() => store.scene)
const status = computed(() => {
    const states = Object.values(store.fragmentSave)
    if (states.includes('conflict')) return { label: '冲突，暂停保存', icon: 'fa-circle-exclamation text-danger' }
    if (states.includes('error')) return { label: '保存失败', icon: 'fa-circle-exclamation text-danger' }
    if (states.includes('saving')) return { label: '保存中', icon: 'fa-circle-notch fa-spin' }
    if (states.includes('dirty')) return { label: '未保存', icon: 'fa-circle' }

    return { label: '已保存', icon: 'fa-circle-check text-success' }
})
const aiDialogOpen = ref(false)
const metaOpen = ref(false)

// 找回已删段落（#8/F9）：接受删除后片段块不在了，场景页保留独立入口；
// 随项目换 key 重挂，旧项目的列表/选态不带入
const deletedOpen = ref(false)

// AI 审校：整场景检测，结果填入妙笔让 Agent 改进
const { checking, run: runAiCheck, report: checkReport, openReport } = useAiCheck()

function checkScene() {
    if (!scene.value) return
    const label = `${scene.value.chapterTitle} · ${scene.value.title || '未命名场景'}`
    void runAiCheck('scene', scene.value.id, label)
}

const povName = computed(() =>
    scene.value?.pov ? store.entityName(scene.value.pov) : '')

const paperScrollEl = useTemplateRef<HTMLElement>('paperScroll')

// 切换场景（左树点击、妙笔跳转等）后纸面回到顶部，不沿用上一个场景的滚动位置；
// 同一场景的数据重载（妙笔/逐章成书随写随现）则保住当前位置，不让纸面跳顶
watch(
    scene,
    (next, prev) => {
        if (!next || next.id !== prev?.id) {
            void nextTick(() => {
                if (paperScrollEl.value) paperScrollEl.value.scrollTop = 0
            })

            return
        }
        const el = paperScrollEl.value
        if (!el) return
        const top = el.scrollTop

        // nextTick 修 Vue 渲染层的位移；双 rAF 再修一次——CodeMirror 在 rAF 测量阶段
        // （整文档替换后的滚动稳定）可能晚一帧把纸面 scrollTop 改写掉
        const restore = () => {
            const cur = paperScrollEl.value
            if (cur && Math.abs(cur.scrollTop - top) > 1) cur.scrollTop = top
        }
        void nextTick(restore)
        requestAnimationFrame(() => requestAnimationFrame(restore))
    },
)

async function updateTitle(value: string) {
    if (!scene.value) return
    const next = value.trim()
    if (next === (scene.value.title ?? '')) return
    await store.updateScene(scene.value.id, { title: next })
}

// ── 场景摘要（纸面行内编辑，失焦保存） ──────────────────────
const summaryEditing = ref(false)
const summaryDraft = ref('')
const summaryEl = ref<HTMLTextAreaElement | null>(null)

function startSummaryEdit() {
    summaryDraft.value = scene.value?.summary ?? ''
    summaryEditing.value = true
    void nextTick(() => summaryEl.value?.focus())
}

async function saveSummary() {
    if (!summaryEditing.value || !scene.value) return
    summaryEditing.value = false
    const next = summaryDraft.value.trim()
    if (next === (scene.value.summary ?? '')) return
    await store.updateScene(scene.value.id, { summary: next || null })
}
</script>

<template>
  <section class="editor-col">
    <template v-if="scene">
      <div class="editor-toolbar-box">
        <div class="editor-toolbar">
          <div class="crumb">
            <span class="crumb-chapter">{{ scene.chapterTitle }}</span>
            <i class="fa-solid fa-angle-right" />
            <span class="crumb-scene">场景</span>
          </div>

          <div class="tool-right">
            <!-- 故事时间线：覆盖中央栏的全书视图，打开时呈激活态 -->
            <!-- 按钮文字都包在 .tool-label 里：中央栏不够宽时按下方容器查询收起，只留图标 -->
            <button
              class="ink-btn ink-btn--sm has-badge"
              :class="{ 'is-on': ui.timelineOpen }"
              title="故事时间线：在阅读顺序之外看清事件先后（Ctrl/Cmd+Shift+T）"
              @click="ui.timelineOpen = !ui.timelineOpen"
            >
              <i class="fa-solid fa-timeline" />
              <span class="tool-label">时间线</span>
            </button>

            <!-- 全书审稿工作台：集中检查、定位并逐条修订全书问题；有错误时带数字徽标 -->
            <button
              class="ink-btn ink-btn--sm has-badge"
              :class="{ 'is-on': ui.reviewOpen }"
              data-action="review-toggle"
              title="全书审稿：集中检查全书问题，逐条定位正文修订"
              @click="ui.reviewOpen = !ui.reviewOpen"
            >
              <i class="fa-solid fa-clipboard-check" />
              <span class="tool-label">审稿</span>
              <span
                v-if="store.errorCount > 0"
                class="entry-badge num"
              >{{ store.errorCount > 99 ? '99+' : store.errorCount }}</span>
            </button>

            <!-- 查找替换工作台：全书批量查找替换，预览勾选后执行（与审稿并列的覆盖层入口） -->
            <button
              class="ink-btn ink-btn--sm"
              :class="{ 'is-on': ui.replaceOpen }"
              data-action="replace-toggle"
              title="查找替换：全书批量查找替换，预览勾选后执行（Ctrl+H / ⌥⌘F）"
              @click="ui.replaceOpen = !ui.replaceOpen"
            >
              <i class="fa-solid fa-repeat" />
              <span class="tool-label">查找替换</span>
            </button>

            <button
              class="ink-btn ink-btn--sm"
              title="整章连读：连续阅读本章全部场景（Esc 回到编辑）"
              @click="ui.chapterRead = scene.chapterId"
            >
              <i class="fa-solid fa-book-open" />
              <span class="tool-label">阅读</span>
            </button>

            <button
              class="ink-btn ink-btn--sm ai-ghost-toggle"
              :class="{ 'is-on': ui.aiGhost }"
              :title="
                ui.aiGhost
                  ? 'AI 行内补全已开启：输入停顿时预测下文（灰色幽灵字），Tab 采纳 / Esc 关闭 / Alt+\\ 手动触发。点击关闭'
                  : 'AI 行内补全已关闭。点击开启：输入停顿时预测下文，Tab 采纳'
              "
              @click="ui.aiGhost = !ui.aiGhost"
            >
              <i class="fa-solid fa-ghost" />
              <span class="tool-label">{{ ui.aiGhost ? '补全开' : '补全关' }}</span>
            </button>

            <button
              class="ink-btn ink-btn--sm"
              :disabled="checking"
              title="AI 味检测本场景，结果自动填入妙笔由它逐条改进"
              @click="checkScene"
            >
              <i :class="checking ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-magnifying-glass'" />
              <span class="tool-label">{{ checking ? '检测中…' : 'AI 审校' }}</span>
            </button>

            <button
              v-if="checkReport"
              class="ink-btn ink-btn--sm ai-report-btn"
              title="查看最近一次 AI 审校报告（关闭对话框不会丢）"
              @click="openReport"
            >
              <i class="fa-solid fa-clipboard-list" />
              <span class="tool-label">审校报告</span>
              <span class="ai-report-badge num">{{ checkReport.result.items.length }}</span>
            </button>

            <ElPopover
              v-model:visible="metaOpen"
              placement="bottom-end"
              :width="380"
              trigger="click"
            >
              <template #reference>
                <button
                  class="ink-btn ink-btn--sm"
                  title="场景设定"
                >
                  <i class="fa-solid fa-sliders" />
                  <span class="tool-label">场景设定</span>
                </button>
              </template>
              <SceneMetaPopover @close="metaOpen = false" />
            </ElPopover>

            <button
              class="ink-btn ink-btn--sm ink-btn--primary"
              :disabled="store.aiWriting"
              @click="aiDialogOpen = true"
            >
              <i :class="store.aiWriting ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-wand-magic-sparkles'" />
              <span class="tool-label">{{ store.aiWriting ? '落墨中…' : '续写' }}</span>
            </button>
          </div>
        </div>
      </div>

      <div
        ref="paperScroll"
        class="paper-scroll"
      >
        <div class="paper">
          <header class="paper-head">
            <div class="paper-chapter seal-font">
              {{ scene.chapterTitle }}
            </div>
            <input
              class="scene-title-input"
              :value="scene.title ?? ''"
              placeholder="场景标题…"
              maxlength="80"
              @change="updateTitle(($event.target as HTMLInputElement).value)"
            >
            <div
              v-if="povName || scene.mood"
              class="paper-meta"
            >
              <span v-if="povName">
                <i class="fa-solid fa-eye" /> {{ povName }}
              </span>
              <span v-if="scene.mood">
                <i class="fa-solid fa-mug-hot" /> {{ scene.mood }}
              </span>
            </div>

            <!-- 场景摘要：写完顺手补一句，AI 写续与全书回顾会用到 -->
            <div
              v-if="summaryEditing"
              class="paper-summary-edit"
            >
              <textarea
                ref="summaryEl"
                v-model="summaryDraft"
                rows="3"
                placeholder="一句话概括这个场景发生了什么（Esc 取消）"
                @blur="saveSummary"
                @keydown.escape.prevent="summaryEditing = false"
              />
            </div>
            <button
              v-else
              class="paper-summary"
              :class="{ 'is-empty': !scene.summary }"
              title="场景摘要——点击编辑"
              @click="startSummaryEdit"
            >
              <i class="fa-solid fa-quote-left" />
              <span>{{ scene.summary || '写一句这场发生了什么…' }}</span>
            </button>
          </header>

          <div class="fragments">
            <FragmentBlock
              v-for="(frag, i) in scene.fragments"
              :key="`${store.root}/${frag.id}`"
              :fragment="frag"
              :index="i"
              :total="scene.fragments.length"
            />
            <div
              v-if="scene.fragments.length === 0 && !store.aiWriting"
              class="paper-empty"
            >
              <i class="fa-solid fa-feather" />
              <p>场景还是一张白纸</p>
              <button
                class="ink-btn ink-btn--sm ink-btn--primary"
                @click="store.insertFragment(null)"
              >
                落笔
              </button>
              <button
                v-if="store.deletedInScene.length"
                class="ink-btn ink-btn--sm"
                @click="deletedOpen = true"
              >
                <i class="fa-solid fa-clock-rotate-left" />
                找回已删段落
              </button>
            </div>

            <!-- AI 流式落墨 -->
            <div
              v-if="store.aiWriting"
              class="ai-ghost"
            >
              <div class="ghost-head">
                <i class="fa-solid fa-feather-pointed" />
                妙笔正在落墨…
                <button
                  class="ghost-stop"
                  @click="store.aiAbandonWait()"
                >
                  停止等待
                </button>
              </div>
              <p class="ghost-text">
                {{ store.aiStreamText || '正在酝酿文字…' }}
              </p>
            </div>

            <div
              v-else-if="scene.fragments.length > 0"
              class="frag-insert-row"
            >
              <button
                class="frag-insert"
                @click="store.insertFragment(null)"
              >
                <i class="fa-solid fa-plus" />
                新段落
              </button>
              <button
                v-if="store.deletedInScene.length"
                class="frag-insert"
                @click="deletedOpen = true"
              >
                <i class="fa-solid fa-clock-rotate-left" />
                找回已删段落
              </button>
            </div>
          </div>
        </div>
      </div>

      <footer class="editor-statusbar">
        <span class="sb-item">
          <i class="fa-solid fa-layer-group" />
          {{ scene.fragments.length }} 段
        </span>
        <span class="sb-sep" />
        <span class="sb-item">
          <i class="fa-solid fa-pen-nib" />
          <span class="num">{{ store.sceneWordCount.toLocaleString() }}</span> 字
        </span>
        <span class="sb-sep" />
        <span class="sb-item">
          <i class="fa-solid fa-book" />
          全书 <span class="num">{{ (store.ws?.totalWords ?? 0).toLocaleString() }}</span> 字
        </span>
        <span class="sb-sep" />
        <span
          v-if="store.stats"
          class="sb-item"
          title="今天写了多少字（手写 + AI），点击看统计"
          @click="ui.activePanel = 'stats'"
        >
          <i class="fa-solid fa-feather" />
          今日 <span class="num">{{ ((store.stats.today.manual ?? 0) + (store.stats.today.ai ?? 0)).toLocaleString() }}</span> 字
        </span>
        <span class="sb-flex" />
        <span class="sb-item sb-status">
          <i
            class="fa-solid"
            :class="status.icon"
          />
          {{ status.label }}
        </span>
      </footer>

      <AiWriteDialog v-model="aiDialogOpen" />
      <DeletedFragmentsDialog
        :key="store.root"
        v-model="deletedOpen"
      />
      <!-- 审校报告（状态在 useAiCheck 单例，全应用单实例挂载） -->
      <AiCheckReportDialog />
    </template>

    <div
      v-else
      class="editor-blank"
    >
      <div class="blank-seal seal-font">
        墨
      </div>
      <p class="text-ink-muted">
        从左侧选择一个场景开始写作
      </p>
    </div>
  </section>
</template>

<style scoped lang="scss">
.editor-col {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  background: transparent;
}

// ── 工具条 ──────────────────────────────────────────────
// 工具条的排布跟「中央栏有多宽」走（右栏展开后中央栏可能只剩三四百像素，窗口宽度
// 在这里不算数）。容器查询只能作用于后代，所以专门包一层做容器（同时间线顶栏）
.editor-toolbar-box {
  flex-shrink: 0;
  container: editor-toolbar / inline-size;
}

.editor-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;

  // 单行、不换行：宽度不够时由面包屑让位（章名省略号），而不是按钮组整组掉到第二行。
  // min-height 而非 height：只有按钮组自己放不下、在组内折行时才会长高
  min-height: 46px;
  padding: 5px 16px;
}

.crumb {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0; // 允许被按钮组挤压，章名走省略号，绝不折行
  font-size: 12.5px;
  color: var(--ink-muted);

  i {
    flex-shrink: 0;
    font-size: 9px;
  }
}

.crumb-chapter {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.crumb-scene {
  flex-shrink: 0;
  white-space: nowrap;
}

.tool-right {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;

  // 兜底：按钮组比中央栏还宽时（只可能在极窄栏），在组内按整只按钮折行，绝不溢出
  max-width: 100%;
  flex-wrap: wrap;

  // 按钮文字绝不折行：窄了由下面的容器查询收起文字，而不是把词拆成两行
  .ink-btn {
    flex-shrink: 0;
    white-space: nowrap;
  }
}

// 中央栏放不下「章名 + 全部带字的按钮」（按钮组带字约 505px，带审校报告约 630px）：
// 次要按钮只留图标（title 仍是完整说明，补全开关靠点亮态区分开关），把位置让给章名；
// 主操作「续写」留字。面包屑按剩余宽度省略
@container editor-toolbar (max-width: 759px) {
  .tool-right .ink-btn:not(.ink-btn--primary) .tool-label {
    display: none;
  }
}

// 更窄：全部只留图标、间距收紧，按钮组靠右；面包屑让无可让（与纸头的章名 / 场景名
// 重复），整条让位。阈值按最坏情况定——带审校报告、续写中（「落墨中…」比「续写」宽）
// 时按钮组约 400px，520px 上面包屑至少还剩 70px；右栏展开 + 900px 窗口时中央栏约 344px
@container editor-toolbar (max-width: 519px) {
  .editor-toolbar {
    justify-content: flex-end;
  }

  .crumb {
    display: none;
  }

  .tool-label {
    display: none;
  }

  .tool-right {
    gap: 6px;

    .ink-btn {
      padding: 0 8px;
    }
  }
}

// AI 行内补全开关 / 时间线开关：开启时以强调色点亮
.ai-ghost-toggle.is-on,
.tool-right .ink-btn.is-on {
  color: var(--ink-accent);
  border-color: var(--ink-accent);
  background: var(--ink-accent-soft);
}

// 审校报告重开入口：有报告时出现，徽标为命中数
.ai-report-btn {
  position: relative;

  .ai-report-badge {
    padding: 0 5px;
    border-radius: 8px;
    background: var(--ink-accent);
    color: var(--btn-primary-color);
    font-size: 10px;
    line-height: 14px;
  }
}

// 审稿入口的未解决错误数角标（写法同 RightDock 的 rail-badge，颜色用危险色）
.tool-right .ink-btn.has-badge {
  position: relative;
}

.entry-badge {
  position: absolute;
  top: -4px;
  right: -4px;
  min-width: 15px;
  height: 15px;
  padding: 0 3px;
  border-radius: 8px;
  background: var(--state-danger);
  color: #fff;
  font-size: 10px;
  line-height: 15px;
  text-align: center;
}

// ── 纸面 ────────────────────────────────────────────────
.paper-scroll {
  flex: 1;
  overflow-y: auto;
  min-height: 0;
}

.paper {
  max-width: 768px;
  margin: 0 auto;
  padding: 30px 48px 60px;
  background: var(--editor-paper-bg);
  border: 1px solid var(--divider);
  border-radius: 14px;
  box-shadow: var(--ui-shadow);
  min-height: calc(100% - 30px);
}

.paper-head {
  text-align: center;
  margin-bottom: 26px;
  padding-bottom: 18px;
  border-bottom: 1px solid var(--divider);
  position: relative;

  &::after {
    content: '';
    position: absolute;
    left: 50%;
    bottom: -1px;
    transform: translateX(-50%);
    width: 56px;
    height: 2px;
    background: var(--editor-rule-color);
  }
}

.paper-chapter {
  font-size: 12px;
  letter-spacing: 0.4em;
  color: var(--ink-accent);
  margin-bottom: 8px;
}

.scene-title-input {
  width: 100%;
  border: none;
  outline: none;
  background: transparent;
  text-align: center;
  font-family: inherit;
  font-size: 22px;
  font-weight: 600;
  color: var(--ink-main);
  padding: 4px 0;

  &::placeholder {
    color: var(--ink-disabled);
  }
}

.paper-meta {
  display: flex;
  justify-content: center;
  gap: 14px;
  margin-top: 8px;
  font-size: 12px;
  color: var(--ink-muted);

  span {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }
}

// 场景摘要：引文式小字，空态显示引导语，点击进入行内编辑
.paper-summary {
  display: flex;
  align-items: baseline;
  justify-content: center;
  gap: 7px;
  max-width: 540px;
  margin: 10px auto 0;
  padding: 2px 10px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 12px;
  line-height: 1.8;
  cursor: pointer;
  transition: background 0.2s, color 0.2s;

  i {
    font-size: 9px;
    color: var(--ink-disabled);
    flex-shrink: 0;
    transform: translateY(-1px);
  }

  span {
    min-width: 0;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
    text-align: left;
  }

  &.is-empty {
    color: var(--ink-disabled);
  }

  &:hover {
    background: var(--surface-2);
    color: var(--ink-main);

    &.is-empty {
      color: var(--ink-accent);
    }
  }
}

.paper-summary-edit {
  display: flex;
  justify-content: center;
  margin-top: 10px;

  textarea {
    width: 100%;
    max-width: 540px;
    min-height: 118px;
    padding: 11px 14px;
    border-radius: 8px;
    border: 1px solid var(--ink-accent);
    background: var(--input-bg);
    color: var(--ink-main);
    font-family: inherit;
    font-size: 14px;
    line-height: 1.8;
    resize: vertical;
    outline: none;

    &::placeholder {
      color: var(--ink-disabled);
    }
  }
}

.fragments {
  display: flex;
  flex-direction: column;
}

.paper-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  padding: 60px 0 30px;
  color: var(--ink-disabled);

  i {
    font-size: 28px;
  }

  p {
    font-size: 13px;
    letter-spacing: 0.15em;
  }
}

.frag-insert-row {
  display: flex;
  justify-content: center;
  gap: 10px;
  padding: 6px 0 2px;
}

.frag-insert {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  padding: 6px 16px;
  border: 1px dashed var(--ui-border);
  border-radius: 20px;
  background: transparent;
  color: var(--ink-disabled);
  font-family: inherit;
  font-size: 12px;
  cursor: pointer;
  transition: all 0.2s;

  &:hover {
    color: var(--ink-accent);
    border-color: var(--ink-accent);
    background: var(--ink-accent-soft);
  }
}

// ── AI 流式落墨 ──────────────────────────────────────────
.ai-ghost {
  margin: 10px 0 4px;
  padding: 16px 18px 18px;
  border: 1px dashed var(--ink-accent);
  border-radius: 12px;
  background: var(--ink-accent-soft);
  animation: ghost-in 0.3s cubic-bezier(0.22, 1, 0.36, 1);

  .ghost-head {
    display: flex;
    align-items: center;
    gap: 7px;
    margin-bottom: 10px;
    font-size: 12px;
    color: var(--ink-accent);
    letter-spacing: 0.1em;

    i {
      animation: float 1.6s ease-in-out infinite;
    }

    .ghost-stop {
      margin-left: auto;
      border: none;
      background: transparent;
      color: var(--ink-muted);
      font-family: inherit;
      font-size: 11.5px;
      letter-spacing: 0.05em;
      cursor: pointer;
      padding: 2px 6px;
      border-radius: 6px;
      transition: all 0.2s;

      &:hover {
        color: var(--state-danger);
        background: color-mix(in srgb, var(--state-danger) 10%, transparent);
      }
    }
  }

  .ghost-text {
    font-size: 17px;
    line-height: 2;
    color: var(--ink-main);
    white-space: pre-wrap;
    word-break: break-word;
    min-height: 34px;
  }
}

@keyframes ghost-in {
  from {
    opacity: 0;
    transform: translateY(8px);
  }
  to {
    opacity: 1;
    transform: none;
  }
}

@keyframes float {
  0%,
  100% {
    transform: translateY(0);
  }
  50% {
    transform: translateY(-3px);
  }
}

// ── 状态栏 ──────────────────────────────────────────────
.editor-statusbar {
  display: flex;
  align-items: center;
  gap: 12px;
  height: 34px;
  padding: 0 18px;
  flex-shrink: 0;
  border-top: 1px solid var(--divider);
  background: var(--statusbar-bg);
  font-size: 11.5px;
  color: var(--ink-muted);
}

.sb-item {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

// 今日码字：点击跳转统计面板
.sb-item[title='今天写了多少字（手写 + AI），点击看统计'] {
  cursor: pointer;
  border-radius: 6px;
  padding: 2px 6px;
  transition: all 0.15s;

  &:hover {
    background: var(--surface-2);
    color: var(--ink-accent);
  }
}

.sb-sep {
  width: 1px;
  height: 12px;
  background: var(--divider);
}

.sb-flex {
  flex: 1;
}

// ── 空白态 ──────────────────────────────────────────────
.editor-blank {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 18px;

  .blank-seal {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 64px;
    height: 64px;
    border-radius: 14px;
    border: 2px solid var(--divider);
    color: var(--ink-disabled);
    font-size: 30px;
  }

  p {
    font-size: 13px;
    letter-spacing: 0.15em;
  }
}
</style>

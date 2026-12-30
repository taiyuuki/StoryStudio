<script setup lang="ts">
import { computed, ref } from 'vue'
import ReviewChapterTree from './ReviewChapterTree.vue'
import ReviewExportButton from './ReviewExportButton.vue'
import ReviewFilters from './ReviewFilters.vue'
import ReviewIssueDetail from './ReviewIssueDetail.vue'
import ReviewIssueList from './ReviewIssueList.vue'
import ReviewStats from './ReviewStats.vue'
import HelpTip from '@/components/common/HelpTip.vue'
import { useReviewStore } from '@/stores/review'
import { useUiStore } from '@/stores/ui'

// 全书审稿工作台 — 盖在中央栏的检查 / 定位 / 修订视图。数据与筛选全在 review
// store（与右栏诊断面板同口径：未解决且未被忽略的问题）；这里只做布局、状态
// 分派与动作接线。打开 / 关闭由 ui.reviewOpen 控制（WorkbenchView 负责首开挂载
// 与焦点），Esc 在视图内关闭。加载编排（打开即拉、compileResult 过期防抖重拉、
// 换书 / 同路径重开重置）全在 review store，视图不设第二个编排点。
const review = useReviewStore()
const ui = useUiStore()

// ── 整屏状态：loading / error / ready / no-data 四种互斥 ────
const viewState = computed<'error' | 'loading' | 'no-data' | 'ready'>(() => {
    if (review.overview) return 'ready'
    if (review.loading) return 'loading'
    if (review.error) return 'error'

    return 'no-data'
})

/** 有数据但全书无未解决问题（章节树照常显示，全部标无问题） */
const isEmpty = computed(() => review.overview != null && review.overview.stats.counts.total === 0)

// ── 索引警告（overview.warnings：不阻断的数据问题，可展开） ──
const warnings = computed(() => review.overview?.warnings ?? [])
const warningsOpen = ref(false)

// ── 窄栏：章节树抽屉（≤560px 时收起，按钮展开） ─────────────
const treeOpen = ref(false)

/** Esc 关闭（焦点在输入控件里时先归控件的原生行为，不关工作台） */
function onKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return
    const tag = (e.target as { tagName?: string } | null)?.tagName
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return
    ui.reviewOpen = false
}
</script>

<template>
  <section
    class="rv-view"
    data-view="review"
    :data-state="viewState"
    aria-label="全书审稿"
    tabindex="-1"
    @keydown="onKeydown"
  >
    <!-- 顶栏：标题 + 书名 + 说明 ｜ 统计 ｜ 动作，压成一条紧凑栏（高约 56px；
         中间统计放不下时整组折到第二行，仍是无边框文字项的轻量语言） -->
    <header class="rv-top">
      <button
        type="button"
        class="ink-btn ink-btn--sm rv-tree-toggle"
        data-action="tree-toggle"
        title="展开 / 收起章节树"
        @click="treeOpen = !treeOpen"
      >
        <i class="fa-solid fa-list-ul" /> 章节
      </button>
      <div class="rv-title-group">
        <h2 class="rv-title">
          全书审稿
        </h2>
        <span
          v-if="review.overview"
          class="rv-book"
          :title="review.overview.bookTitle"
        >{{ review.overview.bookTitle }}</span>
        <HelpTip
          label="关于全书审稿"
          :width="300"
        >
          <p>这里集中检查全书<b>未解决且未被忽略</b>的问题，与右栏诊断面板同口径；统计、归属与修复建议都来自最近一次编译。</p>
          <p>修订正文后点「重新检查」重跑全书；单条忽略的例外可在详情底部展开查看与恢复。点「定位正文」会收起工作台、直接跳到相关段落。</p>
        </HelpTip>
      </div>
      <ReviewStats
        v-if="review.overview"
        class="rv-stats-box"
      />
      <div class="rv-actions">
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="refresh"
          title="重新编译并拉取全书检查结果"
          :disabled="review.loading"
          @click="void review.refresh()"
        >
          <i :class="review.loading ? 'fa-solid fa-circle-notch fa-spin' : 'fa-solid fa-rotate'" />
          重新检查
        </button>
        <ReviewExportButton
          :visible-keys="review.visible.map(i => i.key)"
          :has-filter="review.hasFilter"
        />
        <button
          type="button"
          class="ink-btn ink-btn--sm"
          data-action="close"
          title="收起审稿工作台，回到正文（Esc 也可关闭）"
          @click="ui.reviewOpen = false"
        >
          关闭
        </button>
      </div>
    </header>

    <!-- 刷新失败但旧数据还在：横幅说明「下面还是修改前的内容」，不遮挡内容 -->
    <div
      v-if="review.error && review.overview"
      class="rv-banner"
      role="status"
      data-state="refresh-error"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>更新失败，下面还是修改前的内容：{{ review.error }}</p>
      <button
        type="button"
        class="ink-btn ink-btn--sm"
        data-action="retry"
        :disabled="review.loading"
        @click="void review.load()"
      >
        重试
      </button>
    </div>

    <!-- 数据过期（重拉在途的间隙）：轻提示 -->
    <p
      v-if="review.stale && !review.loading"
      class="rv-updating"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />正在更新…
    </p>

    <!-- 索引警告：不阻断，可展开看明细 -->
    <div
      v-if="warnings.length > 0"
      class="rv-warn"
    >
      <button
        type="button"
        class="rv-warn-toggle"
        data-action="warnings-toggle"
        :aria-expanded="warningsOpen"
        @click="warningsOpen = !warningsOpen"
      >
        <i class="fa-solid fa-triangle-exclamation" />
        <span>索引有 {{ warnings.length }} 处数据问题，统计可能不完整</span>
        <span class="rv-warn-act">· {{ warningsOpen ? '收起' : '展开' }}</span>
      </button>
      <ul
        v-if="warningsOpen"
        class="rv-warn-list"
      >
        <li
          v-for="(w, i) in warnings"
          :key="i"
        >
          {{ w }}
        </li>
      </ul>
    </div>

    <!-- 主体：左章节树 + 右（筛选 / 清单 / 详情） -->
    <div
      class="rv-body"
      :class="{ 'is-tree-open': treeOpen }"
    >
      <aside class="rv-tree-col">
        <ReviewChapterTree />
      </aside>

      <div class="rv-main">
        <!-- 首次加载：骨架态（章节树各区显示「尚未完成检查」） -->
        <div
          v-if="viewState === 'loading'"
          class="rv-state"
          data-state="loading"
        >
          <i class="fa-solid fa-circle-notch fa-spin" />
          <p>正在检查全书…</p>
        </div>

        <!-- 首次加载失败：整屏重试 -->
        <div
          v-else-if="viewState === 'error'"
          class="rv-state"
          data-state="error"
        >
          <i class="fa-solid fa-triangle-exclamation" />
          <p>暂时无法完成检查：{{ review.error }}</p>
          <button
            type="button"
            class="ink-btn ink-btn--sm"
            data-action="retry"
            :disabled="review.loading"
            @click="void review.load()"
          >
            重试
          </button>
        </div>

        <!-- 没有数据也不在加载（项目未打开等）：如实说明 -->
        <div
          v-else-if="viewState === 'no-data'"
          class="rv-state"
          data-state="no-data"
        >
          <i class="fa-solid fa-book" />
          <p>审稿还没有数据</p>
          <p class="rv-state-sub">
            项目打开后这里会自动检查全书
          </p>
        </div>

        <template v-else>
          <!-- 筛选条横跨清单 + 详情（任何宽度都不会被挤进窄列而溢出） -->
          <ReviewFilters class="rv-filter-row" />
          <div class="rv-columns">
            <div class="rv-list-col">
              <!-- 全书干净：空状态（章节树照常显示，全部标无问题） -->
              <div
                v-if="isEmpty"
                class="rv-state"
                data-state="empty"
              >
                <i class="fa-solid fa-circle-check" />
                <p>很好，全书没有未解决的问题</p>
              </div>
              <ReviewIssueList v-else />
            </div>
            <ReviewIssueDetail
              v-if="!isEmpty"
              class="rv-detail-col"
            />
          </div>
        </template>
      </div>
    </div>
  </section>
</template>

<style scoped lang="scss">
// 盖在中央栏上：高于伏笔看板（6）、低于整章阅读（120）。作为覆盖层要撑满父容器
// （inset: 0）；container-type 让断点跟「中央栏实际宽度」走（窗口宽度不算数：
// 右栏展开后 1440 的窗口中央栏只剩 ~790px），只作用于后代。
// 三档布局（按中央栏容器宽）：
// - 基础（720–999px）：两栏——章节树收进「章节」按钮（抽屉覆盖在内容上），
//   清单 1fr ｜ 详情 1fr，各 min 320px；
// - ≥1000px：三栏——树固定 240px 常驻，清单 1fr（min 380px），详情固定 440px
//   （min 380 / max 480）；
// - <720px：上下两段——清单在上（max-height 55%）、详情在下，树仍是抽屉。
// 筛选条在三档里都横跨清单 + 详情（rv-main 纵向的第一行），宽度 ≈ 中央栏或
// 中央栏 − 240（三栏），任何宽度都不会被挤进窄列而横向溢出。
.rv-view {
  position: absolute;
  inset: 0;
  z-index: 7;
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background: var(--surface-solid);
  color: var(--ink-main);
  container-name: rv;
  container-type: inline-size;
  outline: none;

  // 严重度着色的单一出处：后代（含子组件）经 CSS 变量继承取色
  --rv-sev-error: var(--state-danger);
  --rv-sev-warning: var(--state-warning);
  --rv-sev-hint: var(--ink-muted);
  --rv-sev-info: var(--ink-muted);
}

.rv-view:focus-visible {
  outline: none;
}

// ── 顶栏：一条紧凑栏（高约 56px），语言与时间线顶栏同源 ──────
.rv-top {
  flex-shrink: 0;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 14px;
  min-height: 56px;
  padding: 6px 12px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 55%, transparent);
}

.rv-title-group {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

// 章节树抽屉开关：两栏 / 上下两段模式（<1180px）出现
.rv-tree-toggle {
  display: inline-flex;
  flex-shrink: 0;
}

.rv-title {
  margin: 0;
  font-size: 13px;
  font-weight: 600;
  letter-spacing: 0.14em;
  color: var(--ink-main);
  white-space: nowrap;
}

.rv-book {
  min-width: 0;
  font-size: 11.5px;
  color: var(--ink-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

// 统计条占中间：整组放不下时折到第二行（内部仍是轻量文字项）
.rv-stats-box {
  flex: 1 1 auto;
  min-width: 0;
  justify-content: center;
}

.rv-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-left: auto;
  flex-shrink: 0;
}

.ink-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

// ── 刷新失败横幅 / 更新提示 / 索引警告（时间线、看板同款语言） ──
.rv-banner {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 10px;
  padding: 6px 12px;
  border-bottom: 1px solid var(--divider);
  color: var(--state-danger);
  background: color-mix(in srgb, var(--state-danger) 8%, transparent);
  font-size: 11.5px;

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  p {
    flex: 1;
    min-width: 0;
    margin: 0;
    overflow-wrap: anywhere;
  }
}

.rv-updating {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 0;
  padding: 6px 12px;
  color: var(--ink-muted);
  font-size: 11.5px;
}

.rv-warn {
  flex-shrink: 0;
  background: color-mix(in srgb, var(--state-warning) 8%, transparent);
  border-bottom: 1px solid var(--divider);
}

.rv-warn-toggle {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 6px 12px;
  border: none;
  background: transparent;
  color: var(--state-warning);
  font-family: inherit;
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;

  i {
    flex-shrink: 0;
    font-size: 11px;
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.rv-warn-act {
  color: var(--ink-muted);
}

.rv-warn-list {
  margin: 0;
  padding: 2px 12px 8px 33px;
  font-size: 11.5px;
  color: var(--ink-sec);

  li {
    overflow-wrap: anywhere;
  }
}

// ── 主体：基础（720–999px）= 两栏，树是抽屉 ─────────────────
.rv-body {
  flex: 1;
  min-height: 0;
  display: flex;
  position: relative;
}

.rv-tree-col {
  position: absolute;
  inset: 0 auto 0 0;
  width: min(260px, 78%);
  z-index: 2;
  background: var(--surface-solid);
  box-shadow: var(--ui-shadow, 0 6px 24px rgba(0, 0, 0, 0.12));
  padding: 10px 10px 10px 12px;
  display: none;
  min-width: 0;
  min-height: 0;
  overflow: hidden; // 树根已被约束到列宽，这里兜底：内容再超也裁在列内，不外溢
}

.rv-body.is-tree-open .rv-tree-col {
  display: flex;
}

// rv-main 纵向：筛选条先占满整行（横跨清单 + 详情，任何宽度都不会被挤进窄列
// 而溢出），下面才是清单 | 详情的两栏（或 <720px 的上下两段）
.rv-main {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

// 筛选条整行：左右内边距与顶栏对齐，底部 1px 分隔
.rv-filter-row {
  flex-shrink: 0;
  border-bottom: 1px solid var(--divider);
  padding: 8px 12px 10px;
}

.rv-columns {
  flex: 1;
  min-height: 0;
  display: flex;
}

// 清单与详情之间用 1px 竖线分隔，不再套内层卡片边框
.rv-list-col {
  flex: 1 1 0;
  min-width: 320px;
  min-height: 0;
  display: flex;
  flex-direction: column;
  padding: 8px 12px 12px;
}

.rv-detail-col {
  flex: 1 1 0;
  min-width: 320px;
  max-width: 480px;
  min-height: 0;
  border-left: 1px solid var(--divider);
  padding: 8px 12px 12px;
}

// ── 整屏状态（加载 / 失败 / 无数据 / 全书干净） ──────────────
.rv-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 32px 16px;
  color: var(--ink-muted);
  font-size: 13px;
  letter-spacing: 0.1em;
  text-align: center;

  > i {
    font-size: 26px;
    color: var(--ink-disabled);
  }

  &[data-state='empty'] > i {
    color: var(--state-success);
    opacity: 0.8;
  }

  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
}

.rv-state-sub {
  font-size: 11.5px;
  letter-spacing: 0.04em;
  color: var(--ink-muted);
}

// ── ≥1000px：三栏。树常驻固定 240px，清单吃剩余（min 380），详情固定 440 ──
// 最小可容纳 240 + 380 + 380 = 1000（1000 整时详情收缩到 min 380）；默认窗口
// 1440、右栏收起时中央栏 1120 → 树 240 / 清单 ~440 / 详情 ~440
@container rv (min-width: 1000px) {
  .rv-tree-toggle {
    display: none;
  }

  .rv-tree-col {
    position: static;
    width: 240px;
    flex-shrink: 0;
    display: flex;
    box-shadow: none;
    border-right: 1px solid var(--divider);
    overflow: hidden; // 与抽屉模式同款兜底：树内容裁在 240px 列内
  }

  .rv-list-col {
    min-width: 380px;
  }

  .rv-detail-col {
    flex: 0 0 440px;
    min-width: 380px;
    max-width: 480px;
  }
}

// ── <720px：上下两段。清单在上（max-height 55%），详情在下 ────
@container rv (max-width: 719px) {
  .rv-columns {
    flex-direction: column;
    overflow-y: auto;
  }

  .rv-list-col {
    flex: 0 0 auto;
    min-width: 0;
    max-height: 55%;
  }

  .rv-detail-col {
    flex: 1 1 auto;
    min-width: 0;
    max-width: none;
    border-left: none;
    border-top: 1px solid var(--divider);
    padding: 10px 12px 12px;
  }
}
</style>

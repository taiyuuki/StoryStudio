<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, toRef, useId, watch } from 'vue'
import { ElMessage } from 'element-plus'
import { useVirtualList } from '@vueuse/core'
import TimelineCard from './TimelineCard.vue'
import TimelineFilters from './TimelineFilters.vue'
import TimelineStatsBar from './TimelineStatsBar.vue'
import AppearanceHeatmap from './heatmap/AppearanceHeatmap.vue'
import NarrativeStructure from './narrative/NarrativeStructure.vue'
import { chapterIdsFor, rangeLabel } from './timelineViews'
import type { TimelineViewMode } from './timelineViews'
import type { TimelineRow } from '@/stores/timeline'
import { gapLabel, sameTimePhrase, useTimelineStore } from '@/stores/timeline'
import { useDiagIgnore } from '@/composables/useDiagIgnore'
import { useUiStore } from '@/stores/ui'
import { useWorkspaceStore } from '@/stores/workspace'
import { centeredScrollTop, centeringDelta } from '@/utils/timelineScroll'

// 故事时间线 — 覆盖中央栏的独立视图
//
// 顶栏 / 筛选行 / 范围说明 / 可滚动时间轴。长列表走 @vueuse/core 的
// useVirtualList：行高「实测优先、估算兜底」（ResizeObserver 量测写回
// 响应式 Map），上千场景时挂载的卡片保持在几十个的量级。
// 选中是时间线自己的状态（不改 workspace.scene），回正文才切场景。
//
// 同一个入口下还有两个只读视图（角色出场热度图、叙事结构），用顶栏的分段控件切换。
// 三者共用筛选行、范围说明与索引警告；切换只是换掉中央的那一块，编辑器照旧在底下
// 挂着，时间线自己的顺序 / 选中 / 滚动记忆 / 筛选一个都不动。
const timeline = useTimelineStore()
const workspace = useWorkspaceStore()
const ui = useUiStore()
const { askIgnore } = useDiagIgnore()

// ── 视图模式：时间线 / 出场热度 / 叙事结构 ──────────────────
// 模式是偏好不是数据：放在组件里（视图常驻，切书 / 同路径重开都保持），不进 store，
// 也不随会话清空——会话切换清的是数据，不是作者正看着哪个视图
const viewMode = ref<TimelineViewMode>('timeline')

/** 三个视图各自的入口文案与说明；切换控件的顺序即此顺序 */
const VIEW_MODES: readonly { mode: TimelineViewMode; label: string; title: string }[] = [
    { mode: 'timeline', label: '时间线', title: '按故事时间或阅读顺序逐场查看' },
    { mode: 'heatmap', label: '出场热度', title: '角色 × 章节：每个角色在哪几章确认出场' },
    { mode: 'narrative', label: '叙事结构', title: '按阅读顺序看每一章的场景分别承担什么叙事功能' },
]

function setViewMode(mode: TimelineViewMode): void {
    viewMode.value = mode
}

// 两个只读视图不认筛选条件，只认章节范围：由卷 / 章筛选推导（未选卷章 = 全书章节）。
// overview 为空时是空集，派生值不跨项目残留
const chapterIds = computed(() => chapterIdsFor(timeline.overview, timeline.volume, timeline.chapter))
const rangeText = computed(() => rangeLabel(timeline.overview, timeline.volume, timeline.chapter))

/** 有章节才有范围可说（空项目直接是空态，不多一行「全部章节 · 0 章」） */
const hasRange = computed(() => (timeline.overview?.chapters.length ?? 0) > 0)

// ── 索引警告：overview.warnings 是后端给出的「不阻断的数据问题」 ──
// 只如实转述索引给的警告，不下结论（数据缺失 ≠ 角色没出场）；没有警告时整块不占位
const warnings = computed(() => timeline.overview?.warnings ?? [])
const warningsOpen = ref(false)
const warnListId = useId()

// 警告条展开着的时候切书 / 重开：新项目的警告列表不该一上来就替旧项目的「开着」背书
watch(() => timeline.overview, ov => {
    if (!ov) warningsOpen.value = false
})

// ── 虚拟列表：实测高度优先，按行类型估算兜底 ────────────────
// 实测行高放响应式 Map：itemHeight 在虚拟列表的计算里读取它，量测
// 写回（ResizeObserver）后总高与 scrollTo 才会随之逐渐变准
const measured = reactive(new Map<string, number>())

function estimateHeight(row: TimelineRow, expandedId: string | null): number {
    const hit = measured.get(row.key)
    if (hit != null) return hit
    if (row.kind === 'group') return 68
    if (row.kind === 'chapter') return 46

    return row.scene.id === expandedId ? 480 : 104
}

// 行列表必须以引用（而不是解包后的数组）交给虚拟列表：store 属性取出来的是当时的
// 快照数组，索引加载完成、筛选或切换顺序后列表不会再更新（首屏拿到的还是空数组）
const rows = toRef(timeline, 'rows')

const { list, containerProps, wrapperProps, scrollTo } = useVirtualList(rows, {
    itemHeight: (index: number) => {
        const row = rows.value[index]

        return estimateHeight(row, timeline.selectedId)
    },
    overscan: 6,
})

// ── 滚动：记忆 / 恢复 / 定位 ────────────────────────────────
function rememberScroll(e: Event): void {
    const el = e.target as HTMLElement
    timeline.rememberScroll(timeline.order, el.scrollTop)
}

function restoreScroll(): void {
    void nextTick(() => {
        const el = containerProps.ref.value
        if (el) el.scrollTop = timeline.scrollTops[timeline.order] ?? 0
    })
}

// 切换顺序后回到该顺序自己的滚动位置
watch(() => timeline.order, restoreScroll)

// 重新打开也恢复一次：视图常驻（v-show），但 display:none 往返在某些 WebView
// 里会把滚动容器的位置清零，不能指望它自己记得
watch(() => ui.timelineOpen, open => {
    if (open) restoreScroll()
})

// 从热度图 / 叙事结构切回时间线也是同一种往返：时间线主体常驻挂载、只是被 v-show
// 藏起来（保住已渲染的卡片、展开态与容器上的监听），显示回来后把记住的位置放回去
watch(viewMode, mode => {
    if (mode === 'timeline') restoreScroll()
})

/** 滚到某个场景（最早 / 最晚 / 定位当前场景）。场景被当前筛选藏起来时
 *  说明原因——静默不动会被当成按钮坏了 */
function locateScene(id: string): void {
    const idx = timeline.rows.findIndex(r => r.kind === 'card' && r.scene.id === id)
    if (idx < 0) {
        ElMessage.info('这个场景不在当前筛选结果里，清空筛选后再定位')

        return
    }
    const el = containerProps.ref.value
    if (!el) return

    // 目标行多半还没渲染过，只有估算行高：先按估算把窗口摆到位，让目标行
    // 进渲染窗口（设 scrollTop 会触发容器 scroll 事件，虚拟窗口随之下帧换行）；
    // 居中偏差留到渲染后的校正里修，这里不求一次到位
    const expandedId = timeline.selectedId
    let rowTop = listPaddingTop(el)
    for (let i = 0; i < idx; i++) rowTop += estimateHeight(rows.value[i], expandedId)
    const scrollTop = centeredScrollTop(
        rowTop,
        estimateHeight(rows.value[idx], expandedId),
        el.clientHeight,
        el.scrollHeight - el.clientHeight,
    )
    el.scrollTop = scrollTop
    timeline.rememberScroll(timeline.order, scrollTop)
    correctAfterRender(id, scrollIntent)
}

/** 行的内容坐标从包装层的上内边距之后算起（虚拟列表的 wrapperProps 不含包装层
 *  内边距）。从实际样式里读，免得这里和 .tl-list 的样式各写一份、改了一处漏一处 */
function listPaddingTop(el: HTMLElement): number {
    const list = el.firstElementChild as HTMLElement | null

    return list ? Number.parseFloat(getComputedStyle(list).paddingTop) || 0 : 0
}

// 等 nextTick 后再连等两帧：滚动后虚拟窗口靠 scroll 事件换行（下一帧），之后
// ResizeObserver 才把实测行高写回——两帧过去目标行已渲染且布局稳定，量测可信
function onStableLayout(fn: () => void): void {

    // 没有 rAF 的环境（node 单测、个别 WebView）做不了帧对齐，安静跳过
    if (typeof requestAnimationFrame !== 'function') return
    requestAnimationFrame(() => requestAnimationFrame(fn))
}

/** 渲染后的校正：按目标行的真实位置（getBoundingClientRect）算增量补一枪。
 *  期间用户自己滚过就放手，不跟用户抢；目标行没渲染出来也安静跳过。
 *  `intent` 是发起定位时的滚动意图号：拿位置差判断「用户滚过」不行——行高实测
 *  写回会让内容位移，而那正是最需要校正的时候 */
function correctAfterRender(id: string, intent: number): void {
    void nextTick(() => {
        onStableLayout(() => {
            const el = containerProps.ref.value
            if (!el || scrollIntent !== intent) return
            const rowEl = [...el.querySelectorAll<HTMLElement>('[data-row-key]')]
                .find(node => node.dataset.rowKey === `card:${id}`)
            if (!rowEl) return
            const rowRect = rowEl.getBoundingClientRect()
            const boxRect = el.getBoundingClientRect()
            const delta = centeringDelta(
                rowRect.top - boxRect.top,
                rowRect.height,
                el.clientHeight,
                el.scrollTop,
                el.scrollHeight - el.clientHeight,
            )
            if (delta === 0) return
            el.scrollTop += delta
            timeline.rememberScroll(timeline.order, el.scrollTop)
        })
    })
}

function locateCurrent(): void {
    if (workspace.scene) locateScene(workspace.scene.id)
}

// ── 行高实测：ResizeObserver 量测已渲染行，写回让总高与 scrollTo 渐准 ──
let ro: ResizeObserver | null = null
const keyToEl = new Map<string, HTMLElement>()

/** 让观察表跟上当前渲染出来的行：只对换进换出的行增删观察。
 *  滚动时虚拟窗口每帧都在变，整表重挂等于每帧几十次 observe / unobserve */
function syncObserver(): void {
    const rootEl = containerProps.ref.value
    if (!rootEl || !ro) return
    const current = new Map<string, HTMLElement>()
    for (const node of rootEl.querySelectorAll<HTMLElement>('[data-row-key]')) {
        const key = node.dataset.rowKey ?? ''
        if (!key) continue
        current.set(key, node)
    }
    for (const [key, el] of keyToEl) {
        if (current.get(key) !== el) {
            ro.unobserve(el)
            keyToEl.delete(key)
        }
    }
    for (const [key, el] of current) {
        if (keyToEl.has(key)) continue
        keyToEl.set(key, el)
        ro.observe(el)
    }
}

watch(() => list.value.map(x => x.data.key), () => {
    void nextTick(syncObserver)
})

const onRowResize = (entries: ResizeObserverEntry[]) => {
    for (const e of entries) {
        const el = e.target as HTMLElement
        const key = el.dataset.rowKey ?? ''
        const h = e.borderBoxSize?.[0]?.blockSize ?? el.offsetHeight
        if (key && h > 0) measured.set(key, Math.ceil(h))
    }
}

// ── 滚动意图：用户自己滚过（滚轮、触摸、拖滚动条、滚动键）就让定位的校正放手 ──
let scrollIntent = 0

/** 这些按键会滚动容器（方向键另有漫游处理，在 onListKeydown 里计） */
const SCROLL_KEYS = new Set(['PageUp', 'PageDown', ' ', 'Spacebar'])

function markScrollIntent(): void {
    scrollIntent++
}

function onScrollKey(e: KeyboardEvent): void {
    if (SCROLL_KEYS.has(e.key)) scrollIntent++
}

function attachScrollIntent(el: HTMLElement): void {
    el.addEventListener('wheel', markScrollIntent, { passive: true })
    el.addEventListener('touchmove', markScrollIntent, { passive: true })
    el.addEventListener('pointerdown', markScrollIntent, { passive: true })
    el.addEventListener('keydown', onScrollKey)
}

function detachScrollIntent(el: HTMLElement): void {
    el.removeEventListener('wheel', markScrollIntent)
    el.removeEventListener('touchmove', markScrollIntent)
    el.removeEventListener('pointerdown', markScrollIntent)
    el.removeEventListener('keydown', onScrollKey)
}

// 监听只对挂上的那个元素有效，而滚动容器是会换的：索引被清空（切书 / 同路径重开）、
// 空项目、筛选无结果时主体整段被 v-if 链卸掉，数据回来时挂上的是新元素。只在
// onMounted 挂一次的话，新元素上没有监听——滚动意图与翻页键计数从此失效，「定位
// 当前场景」的校正会开始跟用户抢滚动。所以盯住容器元素本身：换了就摘旧挂新
watch(containerProps.ref, (el, prev) => {
    if (prev && prev !== el) detachScrollIntent(prev)
    if (!el) return
    attachScrollIntent(el)

    // 新容器从 0 开始：把当前顺序记住的位置放回去（切书时 store 已清零，恢复到的就是 0）
    restoreScroll()
})

onMounted(() => {
    if (typeof ResizeObserver !== 'undefined') {
        ro = new ResizeObserver(onRowResize)
        void nextTick(syncObserver)
    }

    // 首次挂载（视图刚打开）：store 的 timelineOpen 监听可能已发起加载，
    // 这里只兜底没数据又没在途的情况
    if (!timeline.overview && !timeline.loading && workspace.root) void timeline.load()
})

onBeforeUnmount(() => {
    ro?.disconnect()
    ro = null
    keyToEl.clear()

    // 容器上的监听平时由上面的 watch 跟着元素走；卸载时 watch 先停、子树后卸，
    // 这一次要在这里摘
    const el = containerProps.ref.value
    if (el) detachScrollIntent(el)
})

// ── 键盘漫游：卡片间移动焦点 ────────────────────────────────
function onListKeydown(e: KeyboardEvent): void {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp' && e.key !== 'Home' && e.key !== 'End') return

    // 焦点在展开卡片的表单 / 控件里时，方向键与 Home / End 归它们自己（移动光标、改下拉）
    if ((e.target as HTMLElement).closest?.('.tl-card-body, input, textarea, select')) return
    const rootEl = containerProps.ref.value
    const cur = (e.target as HTMLElement).closest<HTMLElement>('[data-scene-id]')
    if (!rootEl || !cur) return
    scrollIntent++
    if (e.key === 'Home' || e.key === 'End') {

        // 整条列表的首 / 末卡片：虚拟列表里它们多半还没渲染，先把窗口滚过去再聚焦
        e.preventDefault()
        const target = e.key === 'Home' ? firstCardRow() : lastCardRow()
        if (target < 0) return
        scrollTo(target)
        void nextTick(() => {
            const rendered = rootEl.querySelectorAll<HTMLElement>('[data-scene-id]')
            const card = e.key === 'Home' ? rendered[0] : rendered[rendered.length - 1]
            card?.focus()
        })

        return
    }
    const cards = [...rootEl.querySelectorAll<HTMLElement>('[data-scene-id]')]
    const i = cards.indexOf(cur)
    const next = e.key === 'ArrowDown' ? cards[i + 1] ?? null : cards[i - 1] ?? null
    if (!next) return
    e.preventDefault()
    next.focus()
    next.scrollIntoView({ block: 'nearest' })
}

/** 全书第一张 / 最后一张卡片所在行的下标（没有卡片时为 -1） */
function firstCardRow(): number {
    return timeline.rows.findIndex(r => r.kind === 'card')
}

function lastCardRow(): number {
    for (let i = timeline.rows.length - 1; i >= 0; i--) {
        if (timeline.rows[i].kind === 'card') return i
    }

    return -1
}

// 漫游 tabindex：有选中卡时只它可 Tab，否则首卡可 Tab
const cardIds = computed(() =>
    timeline.rows.filter(r => r.kind === 'card').map(r => r.scene.id))

/** Tab 落点：选中的卡片；没有选中（或选中的被筛掉）时，是当前渲染出来的第一张卡。
 *  虚拟列表只渲染视野附近的行——只认全书第一张的话，滚离顶部后列表里没有任何
 *  卡片能被 Tab 到，键盘用户进不来 */
const tabStopId = computed<string | null>(() => {

    // 收窄写进同一个回调（Volar 不把类型收窄带进后续的嵌套函数）
    const rendered = list.value.flatMap(x => x.data.kind === 'card' ? [x.data.scene.id] : [])

    return rendered.includes(timeline.selectedId ?? '') ? timeline.selectedId : rendered[0] ?? null
})

function tabindexOf(id: string): number {
    return tabStopId.value === id ? 0 : -1
}

// ── 卡片动作 ────────────────────────────────────────────────
function toggleCard(id: string): void {
    timeline.select(timeline.selectedId === id ? null : id)
}

// ── 分组标题的辅助文案 ──────────────────────────────────────
function precisionSuffix(precision: string): string {
    if (precision === 'year') return '（仅到年）'
    if (precision === 'month') return '（仅到月）'

    return ''
}

/** 章节标题（模板回调里不访问已收窄的 row.data，Volar 不把收窄带进嵌套函数） */
function chapterTitleOf(chapterId: string): string {
    return timeline.chapters.find(c => c.id === chapterId)?.title ?? ''
}

/** 与上一时间组的间隔：只在相隔够久时显示；两组有一端只到月 / 年时是下限，说「至少」 */
function gapText(gapDays: number | null, gapExact: boolean): string {
    if (gapDays == null || Math.abs(gapDays) < (timeline.overview?.largeJumpDays ?? 360)) return ''

    return `距上一时间点 ${gapLabel(gapDays, gapExact)}`
}

/** 展开卡片的纪元表（时间快捷编辑的历法提示） */
const eras = computed(() => timeline.overview?.eras ?? [])
</script>

<template>
  <section
    class="ink-bg-container tl-view"
    aria-label="故事时间线"
  >
    <div class="paper-texture" />

    <!-- 顶栏（宽窗口下与编辑器工具栏同高；排布随中央栏宽度走，见 .tl-topbar 的容器查询：
         ≥900px 一行、默认两行、≤400px 三行、≤560px 按钮只留图标，任何宽度不溢出不裁切） -->
    <div class="tl-topbar-box">
      <header class="tl-topbar">
        <button
          class="ink-btn ink-btn--sm tl-back"
          title="回到正文继续写作（Ctrl/Cmd+Shift+T 也可切换时间线）"
          @click="ui.timelineOpen = false"
        >
          <i class="fa-solid fa-arrow-left" />
          <span class="tl-btn-text">回到正文</span>
        </button>

        <div class="tl-title">
          <span class="tl-title-main seal-font">故事时间线</span>
          <span class="tl-title-book">{{ timeline.overview?.bookTitle || workspace.ws?.bookTitle || '' }}</span>
        </div>

        <!-- 视图：时间线 / 出场热度 / 叙事结构。三者共用筛选行、范围说明与索引警告 -->
        <div
          class="tl-seg tl-view-seg"
          role="group"
          aria-label="视图"
        >
          <button
            v-for="v in VIEW_MODES"
            :key="v.mode"
            type="button"
            class="tl-seg-item"
            :class="{ 'is-active': viewMode === v.mode }"
            :aria-pressed="viewMode === v.mode"
            :title="v.title"
            @click="setViewMode(v.mode)"
          >
            {{ v.label }}
          </button>
        </div>

        <!-- 排列顺序只管时间线视图 -->
        <div
          v-if="viewMode === 'timeline'"
          class="tl-seg tl-order-seg"
          role="group"
          aria-label="排列顺序"
        >
          <button
            class="tl-seg-item"
            :class="{ 'is-active': timeline.order === 'story' }"
            :aria-pressed="timeline.order === 'story'"
            title="按事件发生的时间先后排列（倒叙 / 插叙一眼可见）"
            @click="timeline.setOrder('story')"
          >
            故事顺序
          </button>
          <button
            class="tl-seg-item"
            :class="{ 'is-active': timeline.order === 'reading' }"
            :aria-pressed="timeline.order === 'reading'"
            title="按章节阅读顺序排列，卡片带时间步标记"
            @click="timeline.setOrder('reading')"
          >
            阅读顺序
          </button>
        </div>

        <div class="tl-tools">
          <!-- 定位当前场景只管时间线视图 -->
          <button
            v-if="viewMode === 'timeline'"
            class="ink-btn ink-btn--sm"
            :disabled="!workspace.scene"
            title="把正在编辑的场景滚到视野中央"
            @click="locateCurrent"
          >
            <i class="fa-solid fa-location-dot" />
            <span class="tl-btn-text">定位当前场景</span>
          </button>
          <button
            class="ink-btn ink-btn--sm tl-diag-btn"
            title="打开右侧栏的诊断面板"
            @click="ui.activePanel = 'diagnostics'"
          >
            <i class="fa-solid fa-clipboard-list" />
            <span class="tl-btn-text">诊断</span>
            <span
              v-if="timeline.issueDiagCount > 0"
              class="tl-diag-badge num"
            >{{ timeline.issueDiagCount }}</span>
          </button>
        </div>
      </header>
    </div>

    <TimelineFilters />

    <!-- 范围说明：三个视图共用一条，说的就是传给热度图 / 叙事结构的章节范围 -->
    <p
      v-if="hasRange"
      class="tl-range"
    >
      <span class="tl-range-cap">范围 ·</span> {{ rangeText }}
    </p>

    <TimelineStatsBar
      v-if="viewMode === 'timeline'"
      @locate="locateScene"
    />

    <!-- 刷新失败但旧数据还在：内联横幅说明这是修改前的内容，给原因与重试。
         不遮挡旧内容（三个视图的主体照常铺开），也不夺焦——role="status" 礼貌
         播报（用户可继续阅读旧数据；整屏打断留给「从没加载成功」的错误态）。
         点重试后 error 清空、横幅退场，「正在更新…」接管；再失败横幅带着
         新原因回来。横幅只在 error 与旧数据并存时出现：索引变化但刷新成功
         的全程不出现 -->
    <div
      v-if="timeline.overview && timeline.error"
      class="tl-stale-banner"
      role="status"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>索引刷新失败，下面还是修改前的内容：{{ timeline.error }}</p>
      <button
        class="ink-btn ink-btn--sm"
        @click="timeline.load()"
      >
        重试
      </button>
    </div>

    <!-- 索引警告：后端给出的「不阻断的数据问题」，逐条如实转述；没有警告时整块不占位 -->
    <div
      v-if="warnings.length > 0"
      class="tl-warn"
    >
      <button
        type="button"
        class="tl-warn-toggle"
        :aria-expanded="warningsOpen"
        :aria-controls="warnListId"
        @click="warningsOpen = !warningsOpen"
      >
        <i class="fa-solid fa-triangle-exclamation" />
        <span>索引有 {{ warnings.length }} 处数据问题，统计可能不完整</span>
        <span class="tl-warn-action">· {{ warningsOpen ? '收起' : '展开' }}</span>
      </button>
      <ul
        v-if="warningsOpen"
        :id="warnListId"
        class="tl-warn-list"
      >
        <li
          v-for="(w, i) in warnings"
          :key="i"
        >
          {{ w }}
        </li>
      </ul>
    </div>

    <!-- 一致性检查未完成：时间问题集合为空，如实提示 -->
    <p
      v-if="timeline.issuesUnavailable"
      class="tl-check-note"
    >
      <i class="fa-solid fa-circle-info" />一致性检查未完成，时间问题暂不可用
    </p>
    <p
      v-else-if="timeline.stale && timeline.loading"
      class="tl-check-note"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />正在更新…
    </p>

    <!-- 首次加载 -->
    <div
      v-if="!timeline.overview && timeline.loading"
      class="tl-state"
      data-state="loading"
    >
      <i class="fa-solid fa-circle-notch fa-spin" />
      <p>正在铺开时间线…</p>
    </div>

    <!-- 加载失败（保留旧数据；无旧数据时给出整屏重试） -->
    <div
      v-else-if="!timeline.overview && timeline.error"
      class="tl-state"
      data-state="error"
    >
      <i class="fa-solid fa-circle-exclamation" />
      <p>时间线加载失败：{{ timeline.error }}</p>
      <button
        class="ink-btn ink-btn--sm"
        @click="timeline.load()"
      >
        重试
      </button>
    </div>

    <!-- 无数据：不在加载、也没有错误，索引却是空的（项目没打开）——说清楚，不留白 -->
    <div
      v-else-if="!timeline.overview"
      class="tl-state"
      data-state="no-data"
    >
      <i class="fa-solid fa-book" />
      <p>时间线还没有数据</p>
      <p class="tl-state-sub">
        项目打开后会自动加载全书的场景索引
      </p>
    </div>

    <!-- 空项目 -->
    <div
      v-else-if="timeline.overview.scenes.length === 0"
      class="tl-state"
      data-state="empty"
    >
      <i class="fa-solid fa-feather" />
      <p>这本书还没有场景</p>
      <button
        class="ink-btn ink-btn--sm"
        @click="ui.timelineOpen = false"
      >
        回到正文
      </button>
    </div>

    <!-- 筛选无结果 -->
    <div
      v-else-if="cardIds.length === 0"
      class="tl-state"
      data-state="no-match"
    >
      <i class="fa-solid fa-filter" />
      <p>没有符合条件的场景</p>
      <button
        class="ink-btn ink-btn--sm"
        @click="timeline.clearFilters()"
      >
        清空筛选
      </button>
    </div>

    <template v-else-if="timeline.overview">
      <!-- 时间轴主体（虚拟列表 + 左侧轴线）：常驻挂载，切到别的视图时只是 v-show 藏起，
           回来时恢复滚动位置（见 watch(viewMode)） -->
      <div
        v-show="viewMode === 'timeline'"
        class="tl-body"
        @keydown="onListKeydown"
      >
        <div
          v-bind="containerProps"
          class="tl-scroll"
          @scroll="rememberScroll"
        >
          <div
            v-bind="wrapperProps"
            class="tl-list"
          >
            <div
              class="tl-axis"
              aria-hidden="true"
            />
            <div
              v-for="row in list"
              :key="row.data.key"
              :data-row-key="row.data.key"
              class="tl-row"
            >
              <span
                class="tl-node"
                :class="{ 'is-group': row.data.kind === 'group' }"
                aria-hidden="true"
              />

              <!-- 故事顺序：时间分组标题 -->
              <div
                v-if="row.data.kind === 'group'"
                class="tl-group"
              >
                <template v-if="row.data.group.kind === 'dated' && row.data.group.time">
                  <span class="tl-group-time">{{ row.data.group.time.label }}<template v-if="precisionSuffix(row.data.group.time.precision)">{{ precisionSuffix(row.data.group.time.precision) }}</template></span>
                  <span
                    v-if="row.data.scenes.length > 1"
                    class="tl-group-sub"
                  >{{ row.data.scenes.length }} 个场景{{ sameTimePhrase(row.data.group.time.precision) }}</span>
                  <span
                    v-if="gapText(row.data.gapDays, row.data.gapExact)"
                    class="tl-group-gap"
                  >{{ gapText(row.data.gapDays, row.data.gapExact) }}</span>
                </template>
                <template v-else-if="row.data.group.kind === 'unplaced'">
                  <span class="tl-group-time tl-group-lost">时间无法定位</span>
                  <span class="tl-group-sub">标了时间，但历法解析不了，未参与排序</span>
                </template>
                <template v-else>
                  <span class="tl-group-time tl-group-unset">未设置时间</span>
                </template>
              </div>

              <!-- 阅读顺序：章节标题行 -->
              <div
                v-else-if="row.data.kind === 'chapter'"
                class="tl-chapter"
              >
                <span class="tl-chapter-no seal-font">第{{ row.data.no }}章</span>
                <span class="tl-chapter-title">{{ row.data.title }}</span>
                <span
                  v-if="row.data.volumeName"
                  class="tl-chapter-vol"
                >{{ row.data.volumeName }}</span>
              </div>

              <!-- 事件卡片 -->
              <TimelineCard
                v-else
                :scene="row.data.scene"
                :step="row.data.step"
                :chapter-title="chapterTitleOf(row.data.scene.chapterId)"
                :chapter-no="row.data.scene.chapterNo"
                :issues="timeline.issuesByScene.get(row.data.scene.id) ?? []"
                :expanded="timeline.selectedId === row.data.scene.id"
                :editing="workspace.scene?.id === row.data.scene.id"
                :selected="timeline.selectedId === row.data.scene.id"
                :tabindex-value="tabindexOf(row.data.scene.id)"
                :entity-name="timeline.entityName"
                :entity-kind="timeline.entityKind"
                :eras="eras"
                @toggle="toggleCard(row.data.scene.id)"
                @enter="timeline.enterScene(row.data.scene.id)"
                @ignore="askIgnore"
                @open-diag="ui.activePanel = 'diagnostics'"
              />
            </div>
          </div>
        </div>
      </div>

      <!-- 只读视图：按需挂载（切走即卸，弹层 / 临时选中随之清掉）；跳转一律走 timeline.enterScene -->
      <AppearanceHeatmap
        v-if="viewMode === 'heatmap'"
        :overview="timeline.overview"
        :visible-indices="timeline.visibleIndices"
        :chapter-ids="chapterIds"
        @enter="timeline.enterScene"
      />
      <NarrativeStructure
        v-if="viewMode === 'narrative'"
        :overview="timeline.overview"
        :visible-indices="timeline.visibleIndices"
        :chapter-ids="chapterIds"
        @enter="timeline.enterScene"
      />
    </template>
  </section>
</template>

<style scoped lang="scss">
.tl-view {
  display: flex;
  flex-direction: column;
  min-height: 0;
  min-width: 0;
}

// ── 顶栏 ────────────────────────────────────────────────
// 顶栏的排布跟「中央栏有多宽」走（窗口宽度在这里不算数：右栏展开后中央栏可能只有
// 420px 左右）。容器查询只能作用于后代，所以专门包一层做容器；条件写在下面
.tl-topbar-box {
  flex-shrink: 0;
  container-name: tl-topbar;
  container-type: inline-size;
}

.tl-topbar {
  display: grid;

  // 默认按两行排：第一行 回到正文 / 标题 / 视图切换，第二行 排列顺序 / 工具（右对齐）。
  // 排列顺序必须跨左两列：它若独占第一列，会把第一列撑到自己的宽度（约 125px），
  // 而「回到正文」只需要 ~90px——标题与视图切换被整体右推，窄栏下直接溢出。
  // 跨列后第一列只由「回到正文」决定，排列顺序在第二行左对齐
  grid-template-columns: auto minmax(0, 1fr) auto;
  grid-template-areas:
    'back title view'
    'order order tools';
  align-items: center;
  align-content: center;
  gap: 6px 16px;

  // 不再固定高度：两行时要长高，单行时仍与编辑器工具栏同高
  min-height: 46px;
  padding: 0 16px;
  border-bottom: 1px solid var(--divider);
}

// 宽得下：全部排成一行
@container tl-topbar (min-width: 900px) {
  .tl-topbar {
    grid-template-columns: auto minmax(0, 1fr) auto auto auto;
    grid-template-areas: 'back title view order tools';
  }
}

// 中央栏较窄：按钮只留图标（title 仍是完整说明），把位置让给切换控件；
// 视图切换三项是不换行的整体（约 190px），内边距收小后 ~175px，188px 里也放得下
@container tl-topbar (max-width: 560px) {
  .tl-btn-text {
    display: none;
  }

  .tl-view-seg .tl-seg-item {
    padding: 0 6px;
  }
}

// 更窄（右栏展开 + 900px 窗口时中央栏只有 220px）改三行：回到正文 + 标题 + 工具 /
// 视图切换独占一行 / 排列顺序独占一行。两行排布里「排列顺序 + 工具」并排至少要
// ~330px，344px 与 220px 的中央栏都放不下；拆开独占一行后各自都远小于内容宽
@container tl-topbar (max-width: 400px) {
  .tl-topbar {
    grid-template-areas:
      'back title tools'
      'view view view'
      'order order order';
  }

  // 独占一行的分段控件居中；背景条不随轨道拉伸。选择器带 .tl-topbar 提一级特异性：
  // 容器查询不参与级联排序，下面的单类规则（start / end）会盖掉同特异性的查询内规则
  .tl-topbar .tl-view-seg,
  .tl-topbar .tl-order-seg {
    justify-self: center;
  }

  // 极窄时标题轨道只剩 20–40px，装不下完整主字（~70px）：flex-shrink: 0 在这里只会
  // 把文字怼到右邻的工具按钮上（重叠比省略更糟），恢复收缩让省略号接管。
  // 两级类名同样是提特异性——基础规则 .tl-title .tl-title-main 在文件更靠后
  .tl-topbar .tl-title .tl-title-main {
    flex-shrink: 1;
  }
}

.tl-back {
  grid-area: back;
}

.tl-title {
  grid-area: title;
  display: flex;
  align-items: baseline;
  gap: 10px;
  min-width: 0;

  .tl-title-main {
    font-size: 14px;
    color: var(--ink-accent);
    white-space: nowrap;

    // 标题轨道被挤窄时以省略号收场：溢出会画到右邻的视图切换控件下面
    // （nowrap 文字的溢出不会撑大滚动宽度，只会盖住别的控件，必须在这里截住）
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;

    // 书名先让位：主字与书名默认等比收缩，420px 档主字会被挤成「故事时…」——
    // 书名是次要信息且自带省略处理，收缩全部让给它，主字保持完整。
    // 极窄档（≤400px，标题轨道可能只剩二三十px）在下面容器查询里恢复收缩
    flex-shrink: 0;
  }

  .tl-title-book {
    font-size: 12px;
    color: var(--ink-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
}

// 顺序切换分段控件（诊断面板 .dp-filter 同款语言）
.tl-seg {
  display: inline-flex;
  gap: 4px;
  padding: 3px;
  border-radius: 8px;
  background: var(--surface-2);
}

.tl-view-seg {
  grid-area: view;
  justify-self: end;
}

.tl-order-seg {
  grid-area: order;
  justify-self: start;
}

.tl-seg-item {
  display: inline-flex;
  align-items: center;
  height: 24px;
  padding: 0 10px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--ink-sec);
  font-family: inherit;
  font-size: 11.5px;
  cursor: pointer;
  transition: all 0.2s;
  white-space: nowrap;

  &.is-active {
    background: var(--ink-accent-soft);
    color: var(--ink-accent);
  }
}

.tl-tools {
  grid-area: tools;
  justify-self: end;
  display: flex;
  align-items: center;
  gap: 8px;
}

.tl-diag-btn {
  position: relative;
}

.tl-diag-badge {
  padding: 0 5px;
  border-radius: 8px;
  background: var(--ink-accent);
  color: var(--btn-primary-color);
  font-size: 10px;
  line-height: 14px;
}

// ── 范围说明（三个视图共用一条） ────────────────────────
.tl-range {
  flex-shrink: 0;
  padding: 4px 16px;
  font-size: 11.5px;
  line-height: 16px;
  color: var(--ink-muted);
  border-bottom: 1px solid var(--divider);
}

.tl-range-cap {
  color: var(--ink-sec);
  letter-spacing: 0.08em;
}

// ── 索引警告（沿用 .tl-check-note 的语言） ──────────────
.tl-warn {
  flex-shrink: 0;
  background: color-mix(in srgb, var(--ink-warning) 8%, transparent);
  border-bottom: 1px solid var(--divider);
}

.tl-warn-toggle {
  display: flex;
  align-items: center;
  gap: 7px;
  width: 100%;
  padding: 6px 16px;
  border: none;
  background: transparent;
  color: var(--ink-warning);
  font-family: inherit;
  font-size: 11.5px;
  text-align: left;
  cursor: pointer;
  transition: background 0.2s;

  &:hover {
    background: color-mix(in srgb, var(--ink-warning) 14%, transparent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }

  i {
    font-size: 11px;
  }
}

.tl-warn-action {
  flex-shrink: 0;
  text-decoration: underline;
  text-underline-offset: 2px;
}

.tl-warn-list {
  padding: 0 16px 8px 35px;
  list-style: none;
  font-size: 11.5px;
  line-height: 1.6;
  color: var(--ink-warning);

  li {
    overflow-wrap: anywhere;

    &::before {
      content: '·';
      margin-right: 8px;
    }
  }
}

// ── 提示条 ──────────────────────────────────────────────
.tl-check-note {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 6px 16px;
  font-size: 11.5px;
  color: var(--ink-warning);
  background: color-mix(in srgb, var(--ink-warning) 8%, transparent);
  border-bottom: 1px solid var(--divider);

  i {
    font-size: 11px;
  }
}

// ── 刷新失败的过期横幅（沿用提示条的语言，换 danger 色：这是失败不是提醒） ──
// 不遮挡旧内容、不夺焦：主体照常铺开，用户可以一边读旧数据一边决定重不重试
.tl-stale-banner {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 6px 16px;
  font-size: 11.5px;
  color: var(--state-danger);
  background: color-mix(in srgb, var(--state-danger) 8%, transparent);
  border-bottom: 1px solid var(--divider);

  i {
    font-size: 11px;
    flex-shrink: 0;
  }

  p {
    flex: 1;
    min-width: 0;
    margin: 0;
    overflow-wrap: anywhere;
  }

  button {
    flex-shrink: 0;
  }
}

// ── 状态区 ──────────────────────────────────────────────
.tl-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
  color: var(--ink-disabled);
  font-size: 13px;
  letter-spacing: 0.1em;

  i {
    font-size: 26px;
  }

  p {
    margin: 0;
  }

  // 空态的补充说明：正常字距，不当标题念
  .tl-state-sub {
    font-size: 12px;
    letter-spacing: normal;
  }
}

// ── 时间轴 ──────────────────────────────────────────────
.tl-body {
  flex: 1;
  min-height: 0;
  display: flex;
}

.tl-scroll {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
}

.tl-list {
  position: relative;
  padding: 14px 0 40px;
}

// 左侧竖向轴线（内容随滚动，跨全部行）
.tl-axis {
  position: absolute;
  left: 25px;
  top: 0;
  bottom: 0;
  width: 2px;
  background: color-mix(in srgb, var(--ink-accent) 28%, transparent);
  pointer-events: none;
}

.tl-row {
  position: relative;
  padding: 0 24px 10px 56px;
}

// 轴上节点圆点
.tl-node {
  position: absolute;
  left: 21px;
  top: 22px;
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: var(--bg-main);
  border: 2px solid color-mix(in srgb, var(--ink-accent) 55%, transparent);

  &.is-group {
    background: var(--ink-accent);
  }
}

// 分组标题行
.tl-group {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 14px;
  padding: 4px 0 2px;
  min-height: 32px;
}

.tl-group-time {
  font-size: 14px;
  font-weight: 600;
  color: var(--ink-accent);
  letter-spacing: 0.04em;
}

.tl-group-lost {
  color: var(--ink-warning);
}

.tl-group-unset {
  color: var(--ink-muted);
}

.tl-group-sub {
  font-size: 11.5px;
  color: var(--ink-muted);
}

.tl-group-gap {
  font-size: 11.5px;
  color: var(--ink-sec);

  &::before {
    content: '·';
    margin-right: 8px;
    color: var(--ink-disabled);
  }
}

// 章节标题行（阅读顺序）
.tl-chapter {
  display: flex;
  align-items: baseline;
  gap: 10px;
  padding: 4px 0 2px;
  min-height: 30px;
}

.tl-chapter-no {
  font-size: 12px;
  color: var(--ink-accent);
}

.tl-chapter-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--ink-main);
}

.tl-chapter-vol {
  font-size: 11px;
  color: var(--ink-muted);
}
</style>

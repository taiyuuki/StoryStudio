<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import {
    type HeatmapColumn,
    type HeatmapRow,
    NO_DATA_MARK,
    UNNAMED_CHARACTER,
    buildAppearanceHeatmap,
    cellTitle,
    columnBadge,
    columnTitle,
    filterHeatmapRows,
    heatLevel,
    heatmapCell,
    scenePlace,
    sceneTitle,
} from './appearanceHeatmap'
import {
    type GridPos,
    HEATMAP_COL_W,
    HEATMAP_FALLBACK_HEIGHT,
    HEATMAP_FALLBACK_WIDTH,
    HEATMAP_HEADER_H,
    HEATMAP_LABEL_W,
    HEATMAP_ROW_H,
    clampOffset,
    columnWindow,
    firstFocusable,
    isRoamKey,
    maxScrollOffset,
    revealColumnOffset,
    revealRowOffset,
    roamTarget,
    rowWindow,
} from './heatmapWindow'
import type { TimelineOverviewDto } from '@/api/backend'

// 角色出场热度图 — 只读视图：哪个角色在哪几章有确认出场、连续哪些章没有记录
//
// 数据与筛选全部来自 props（overview 索引 + 命中的场景下标 + 要显示的章节）。
// 统计在 appearanceHeatmap.ts 里一趟算完，窗口化与键盘漫游在 heatmapWindow.ts 里
// 是纯函数；这里只做搬运与渲染：滚动位置 → 行 / 列窗口，格子 → 文案与样式，
// 点格子 → 命中场景弹层 → 选定后才 emit('enter')。组件不加载任何数据、不碰 store，
// 进入正文由父组件编排。
//
// 长篇性能：格子总数可达数万，只渲染「视口 + overscan」里的行 × 列；总尺寸由画布
// 撑满，滚动条如实反映全书篇幅。拿不到布局尺寸时（SSR、挂载前）按默认视口开窗，
// 首屏一定看得到数据。窗口外的格子不渲染（不用 content-visibility），
// 弹层定位只量已经渲染出来的那个格子。
const props = defineProps<{
    overview:       TimelineOverviewDto
    visibleIndices: readonly number[]
    chapterIds:     readonly string[]
}>()

const emit = defineEmits<{ enter: [sceneId: string] }>()

// ── 表与查找 ────────────────────────────────────────────────
const heat = computed(() => buildAppearanceHeatmap(props.overview, props.visibleIndices, props.chapterIds))
const colCount = computed(() => heat.value.columns.length)

const query = ref('')

/** 查找后保留的热度图行下标（行序不变） */
const shownRows = computed(() => filterHeatmapRows(heat.value.rows, query.value))
const rowCount = computed(() => shownRows.value.length)

function onQueryInput(e: Event): void {
    const el = e.target as HTMLInputElement | null
    query.value = el?.value ?? ''
}

// ── 窗口：滚动位置 + 视口尺寸 → 行 / 列窗口 ─────────────────
// 滚动位置是组件自己的响应式状态：scroll 事件写它，键盘漫游也直接写它，
// 所以「先滚进窗口再聚焦」可以在 nextTick 内确定地完成，不用等浏览器派发 scroll
const scrollTop = ref(0)
const scrollLeft = ref(0)
const viewport = ref({ width: HEATMAP_FALLBACK_WIDTH, height: HEATMAP_FALLBACK_HEIGHT })

const rowsWindow = computed(() => rowWindow(scrollTop.value, viewport.value.height, rowCount.value))
const colsWindow = computed(() => columnWindow(scrollLeft.value, viewport.value.width, colCount.value))

// ── 总尺寸：虚拟掉的行 / 列由画布撑出来 ──────────────────────
/** 尺寸常量只定义在 heatmapWindow.ts，这里以 CSS 变量下发，样式与定位数学共用一份 */
const SIZE_VARS: Record<string, string> = {
    '--hm-row-h':    `${HEATMAP_ROW_H}px`,
    '--hm-header-h': `${HEATMAP_HEADER_H}px`,
    '--hm-label-w':  `${HEATMAP_LABEL_W}px`,
    '--hm-col-w':    `${HEATMAP_COL_W}px`,
}

const canvasStyle = computed(() => ({
    minWidth: `${HEATMAP_LABEL_W + colCount.value * HEATMAP_COL_W}px`,
    height:   `${HEATMAP_HEADER_H + rowCount.value * HEATMAP_ROW_H}px`,
}))
const bodyStyle = computed(() => ({ top: `${HEATMAP_HEADER_H}px`, height: `${rowCount.value * HEATMAP_ROW_H}px` }))

// 表头格与数据格共用同一个起点，横向滚动时才对得齐
const cellsMargin = computed(() => ({ marginLeft: `${colsWindow.value.start * HEATMAP_COL_W}px` }))

// ── 可聚焦判定：有出场记录的格子才能点、才能聚焦 ─────────────
function isFocusable(heatRow: number, col: number): boolean {
    return (heatmapCell(heat.value, heatRow, col)?.count ?? 0) > 0
}

/** 漫游坐标里的「行」是显示行（查找后剩下的行），被查找藏起来的行直接跳过 */
function focusableView(viewRow: number, col: number): boolean {
    const heatRow = shownRows.value[viewRow]

    return heatRow !== undefined && isFocusable(heatRow, col)
}

function viewRowOf(heatRow: number): number {
    return shownRows.value.indexOf(heatRow)
}

// ── 命中场景弹层：列出这一格的场景，选定后才 emit('enter') ─────
const rootEl = ref<HTMLElement | null>(null)
const scrollerEl = ref<HTMLElement | null>(null)
const popEl = ref<HTMLElement | null>(null)

/** 上次聚焦的格子（热度图行下标 + 列下标）：查找词变化后仍指向同一个角色 */
const focusPos = ref<GridPos | null>(null)

/** 只记「哪一格」与高亮项：场景列表每次都从当前的表里取，数据一变列表立刻跟着变 */
const picker = ref<{ row: number; col: number; active: number } | null>(null)
const popStyle = ref<Record<string, string>>({})
let triggerPos: GridPos | null = null
let outsideListening = false

const pickerRow = computed<HeatmapRow | null>(() => picker.value ? heat.value.rows[picker.value.row] ?? null : null)
const pickerColumn = computed<HeatmapColumn | null>(() => picker.value ? heat.value.columns[picker.value.col] ?? null : null)
const pickerScenes = computed(() => {
    if (!picker.value) return []

    return heatmapCell(heat.value, picker.value.row, picker.value.col)?.scenes ?? []
})
const pickerTitle = computed(() => {
    const row = pickerRow.value
    const column = pickerColumn.value
    if (!row || !column) return ''

    return cellTitle(row, column, { count: pickerScenes.value.length, scenes: [] })
})

/** 高亮项：列表变短时夹回最后一项 */
const pickerActive = computed(() => Math.min(picker.value?.active ?? 0, Math.max(0, pickerScenes.value.length - 1)))

/** 弹层宽与最大高：定位时按下限 / 上限估位，列表再长也在弹层内部滚动 */
const POP_W = 280
const POP_MAX_H = 340
const POP_GAP = 4
const POP_MARGIN = 8

/** 下方至少留这么高才往下放，否则翻到上方 */
const POP_MIN_ROOM = 120

/** 弹层贴着格子放：下方放不下就翻到上方；左右不出窗口。只量已经渲染出来的那个格子 */
function popoverStyle(el: HTMLElement | null): Record<string, string> {
    if (!el || typeof el.getBoundingClientRect !== 'function' || typeof window === 'undefined') return {}
    const rect = el.getBoundingClientRect()
    const vw = window.innerWidth
    const vh = window.innerHeight
    const left = Math.max(POP_MARGIN, Math.min(rect.left, vw - POP_W - POP_MARGIN))
    const roomBelow = vh - rect.bottom - POP_GAP - POP_MARGIN
    const roomAbove = rect.top - POP_GAP - POP_MARGIN
    const below = roomBelow >= POP_MIN_ROOM || roomBelow >= roomAbove

    return below
        ? { left: `${left}px`, top: `${rect.bottom + POP_GAP}px`, maxHeight: `${Math.max(POP_MIN_ROOM, Math.min(POP_MAX_H, roomBelow))}px` }
        : { left: `${left}px`, bottom: `${vh - rect.top + POP_GAP}px`, maxHeight: `${Math.max(POP_MIN_ROOM, Math.min(POP_MAX_H, roomAbove))}px` }
}

/** 点击弹层外部就收起。捕获阶段监听，先于目标自己的处理 */
function onDocPointerDown(e: Event): void {
    const pop = popEl.value
    const target = e.target as Node | null
    if (pop && target && typeof pop.contains === 'function' && pop.contains(target)) return
    closePicker(false)
}

function addOutsideListener(): void {
    if (typeof document === 'undefined' || typeof document.addEventListener !== 'function') return
    document.addEventListener('pointerdown', onDocPointerDown, true)
    outsideListening = true
}

function removeOutsideListener(): void {
    if (!outsideListening) return
    if (typeof document !== 'undefined' && typeof document.removeEventListener === 'function') {
        document.removeEventListener('pointerdown', onDocPointerDown, true)
    }
    outsideListening = false
}

function focusOption(index: number): void {
    const options = popEl.value?.querySelectorAll?.<HTMLElement>('.hm-pop-item') ?? []
    options[index]?.focus?.()
}

function openPicker(pos: GridPos, el: HTMLElement | null): void {
    if (!isFocusable(pos.row, pos.col)) return
    focusPos.value = pos
    triggerPos = pos
    picker.value = { row: pos.row, col: pos.col, active: 0 }
    popStyle.value = popoverStyle(el)
    addOutsideListener()
    void nextTick(() => focusOption(0))
}

function closePicker(restoreFocus: boolean): void {
    const wasOpen = picker.value !== null
    picker.value = null
    removeOutsideListener()
    if (!wasOpen || !restoreFocus || !triggerPos) return

    // 焦点还给原来的格子（它可能被窗口换出去过，focusCell 会先把它滚回窗口）
    void focusCell(triggerPos)
}

function setActive(index: number): void {
    if (picker.value && picker.value.active !== index) picker.value.active = index
}

/** 选定场景：关掉弹层，只发一次 enter（原生 click 与键盘激活都走这里，弹层已关就不重复发） */
function pick(sceneId: string): void {
    if (!picker.value) return
    closePicker(false)
    emit('enter', sceneId)
}

function onPopKeydown(e: KeyboardEvent): void {
    const cur = picker.value
    const n = pickerScenes.value.length
    if (!cur || n === 0) return
    if (e.key === 'Escape') {
        e.preventDefault()
        e.stopPropagation()
        closePicker(true)

        return
    }
    let next = -1
    if (e.key === 'ArrowDown') next = (cur.active + 1) % n
    else if (e.key === 'ArrowUp') next = (cur.active + n - 1) % n
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = n - 1
    else if (e.key === 'PageUp' || e.key === 'PageDown') {

        // 翻页键会滚动后面的表格，把弹层留在原地指着别的格子：拦下
        e.preventDefault()

        return
    }
    if (next < 0) return
    e.preventDefault()
    cur.active = next
    void nextTick(() => focusOption(next))
}

// 这一格被筛成 0（不再可点）时弹层没有内容可列：收起
watch(() => picker.value !== null && !isFocusable(picker.value.row, picker.value.col), dead => {
    if (dead) closePicker(false)
})

// 索引更新 / 外部改动 / 切书：弹层里的场景来自旧数据，关掉；键盘焦点里的场景目标一并清掉。
// 查找词保留——作者找的那个人多半还是同一个人
watch(() => props.overview, () => {
    closePicker(false)
    focusPos.value = null
})

// ── 滚动：scroll 事件写回位置；格子从弹层底下移走时收起弹层 ────
function applyScroll(top: number | null, left: number | null): void {
    const el = scrollerEl.value
    if (top != null) scrollTop.value = top
    if (left != null) scrollLeft.value = left
    if (!el) return
    if (top != null && typeof el.scrollTop === 'number') el.scrollTop = top
    if (left != null && typeof el.scrollLeft === 'number') el.scrollLeft = left

    // 浏览器会把越界的值夹回去，夹过之后不一定再派发 scroll 事件：以元素的真实位置为准
    if (typeof el.scrollTop === 'number') scrollTop.value = el.scrollTop
    if (typeof el.scrollLeft === 'number') scrollLeft.value = el.scrollLeft
}

function onScroll(): void {
    const el = scrollerEl.value
    if (!el) return
    if (typeof el.scrollTop === 'number') scrollTop.value = el.scrollTop
    if (typeof el.scrollLeft === 'number') scrollLeft.value = el.scrollLeft

    // 不让弹层继续指着已经移走的格子
    if (picker.value) closePicker(false)
}

// 行 / 列变少、视口变大时，记着的滚动位置可能已经越过末尾：夹回范围内
watch([rowCount, colCount, viewport], () => {
    applyScroll(
        clampOffset(
            scrollTop.value,
            maxScrollOffset(rowCount.value * HEATMAP_ROW_H, HEATMAP_HEADER_H, viewport.value.height),
        ),
        clampOffset(
            scrollLeft.value,
            maxScrollOffset(colCount.value * HEATMAP_COL_W, HEATMAP_LABEL_W, viewport.value.width),
        ),
    )
})

// ── 视口尺寸：跟着「此刻真实的滚动元素」走 ────────────────────
// 滚动容器与空态互斥渲染：查找无结果的行内空态、整块空态都会把 .hm-scroller 整段
// 换掉。只在挂载时监听一次的话，元素一被替换，observer 就盯着已卸载的旧元素，
// 拉宽 / 拉窄再也量不到，窗口停在旧视口上、可见区留白。所以监听跟着模板 ref 走：
// ref 一指向新元素就解绑旧的、立即重新量测、监听新的；元素变空（空态期间）只解绑，
// 卸载时统一释放。元素从无到有（含初始挂载）也走这条路，不再单独挂在 onMounted。
let resizeObserver: ResizeObserver | null = null

function measure(): void {
    const el = scrollerEl.value
    if (!el) return
    const width = typeof el.clientWidth === 'number' && el.clientWidth > 0 ? el.clientWidth : viewport.value.width
    const height = typeof el.clientHeight === 'number' && el.clientHeight > 0 ? el.clientHeight : viewport.value.height
    if (width !== viewport.value.width || height !== viewport.value.height) viewport.value = { width, height }
}

watch(scrollerEl, (el, prev) => {
    if (prev) resizeObserver?.unobserve(prev)
    if (!el) return
    if (typeof ResizeObserver !== 'undefined') {
        resizeObserver ??= new ResizeObserver(() => measure())
        resizeObserver.observe(el)
    }
    measure()

    // 新元素从 0 开始滚，记着的位置未必还在原地：先夹进当前范围再还原上去
    // （applyScroll 以元素的真实位置为准回写），「组件状态里的位置」与「真实元素的
    // 位置」才一致，窗口不会算到视野外。查找把行清成 0 时状态已被夹成 0，这里自然
    // 回到顶部；整块空态往返则停在刚才看的地方。
    applyScroll(
        clampOffset(scrollTop.value, maxScrollOffset(rowCount.value * HEATMAP_ROW_H, HEATMAP_HEADER_H, viewport.value.height)),
        clampOffset(scrollLeft.value, maxScrollOffset(colCount.value * HEATMAP_COL_W, HEATMAP_LABEL_W, viewport.value.width)),
    )
}, { flush: 'post' })

onBeforeUnmount(() => {
    resizeObserver?.disconnect()
    resizeObserver = null
    closePicker(false)
})

// ── 键盘漫游：一个 Tab 落点，方向键在格子间移动 ──────────────
const tabStop = computed<GridPos | null>(() => {
    const pos = focusPos.value
    if (pos) {
        const viewRow = viewRowOf(pos.row)
        const inWindow = viewRow >= rowsWindow.value.start && viewRow < rowsWindow.value.end
            && pos.col >= colsWindow.value.start && pos.col < colsWindow.value.end

        // 还在窗口里且仍可聚焦就沿用；否则（被滚出去了、被筛成 0 了）落到窗口里第一个可聚焦的格
        if (inWindow && isFocusable(pos.row, pos.col)) return pos
    }
    const first = firstFocusable(rowsWindow.value, colsWindow.value, focusableView)

    return first ? { row: shownRows.value[first.row]!, col: first.col } : null
})

function cellElement(pos: GridPos): HTMLElement | null {
    const root = rootEl.value
    if (!root?.querySelectorAll) return null
    const rowEl = root.querySelectorAll<HTMLElement>(`[data-heat-row="${pos.row}"]`)[0]
    if (!rowEl) return null

    return rowEl.querySelectorAll<HTMLElement>('.hm-cell')[pos.col - colsWindow.value.start] ?? null
}

/** 把焦点交给某个格子：先滚进可见区（窗口随之换行 / 换列），渲染后再聚焦。
 *  窗口是滚动偏移的派生值，所以 nextTick 之后目标格一定已经渲染出来 */
async function focusCell(pos: GridPos): Promise<void> {
    focusPos.value = pos
    const viewRow = viewRowOf(pos.row)
    if (viewRow < 0) return
    applyScroll(
        revealRowOffset(scrollTop.value, viewport.value.height, viewRow),
        revealColumnOffset(scrollLeft.value, viewport.value.width, pos.col),
    )
    await nextTick()
    cellElement(pos)?.focus?.()
}

function onCellKeydown(e: KeyboardEvent, heatRow: number, col: number): void {
    if (!isRoamKey(e.key)) return
    const viewRow = viewRowOf(heatRow)
    if (viewRow < 0) return

    // Enter / 空格交给 button 原生的 click（打开命中列表），这里只管方向键与 Home / End
    e.preventDefault()
    const target = roamTarget(
        { row: viewRow, col },
        e.key,
        { rows: rowCount.value, cols: colCount.value },
        focusableView,
    )
    if (target) void focusCell({ row: shownRows.value[target.row]!, col: target.col })
}

function onCellClick(e: MouseEvent, heatRow: number, col: number): void {
    openPicker({ row: heatRow, col }, e.currentTarget as HTMLElement | null)
}

// ── 空态与提示 ──────────────────────────────────────────────
const emptyState = computed<{ icon: string; text: string; sub: string } | null>(() => {
    const h = heat.value
    if (props.overview.scenes.length === 0) {
        return { icon: 'fa-solid fa-feather', text: '这本书还没有场景', sub: '' }
    }
    if (h.rows.length === 0) {
        return {
            icon: 'fa-solid fa-user',
            text: '设定里还没有角色',
            sub:  '热度图一行一个角色，只统计设定里的角色实体。在设定里添加角色后，这里会逐行显示各章的出场记录。',
        }
    }
    if (h.visibleSceneCount === 0) {
        return {
            icon: 'fa-solid fa-filter',
            text: '没有符合条件的场景',
            sub:  '放宽或清空筛选后，这里会按角色 × 章节显示确认出场的场景数。',
        }
    }
    if (h.columns.length === 0) {
        return {
            icon: 'fa-solid fa-book',
            text: '没有可显示的章节',
            sub:  '当前章节范围里没有任何章节，所以没有可统计的列。',
        }
    }
    if (!h.bookHasAppearance) {
        return {
            icon: 'fa-solid fa-pen-nib',
            text: '这本书还没有任何角色出场锚点',
            sub:  '统计依据：数字来自片段开头的出场锚点（appears），只统计角色；没标注锚点的场景不计入，所以这里全空不代表角色没出场。',
        }
    }
    if (!h.hasAppearance) {
        return {
            icon: 'fa-solid fa-filter',
            text: '当前筛选结果里没有任何出场记录',
            sub:  '全书有出场锚点，但命中的场景里没有角色出场记录——这是筛选范围所致，不代表角色没出场。',
        }
    }

    return null
})

/** 表格照常显示时，把「哪些列没有数据、为什么」再说一遍 */
const note = computed(() => {
    const filtered = heat.value.columns.filter(c => c.state === 'filtered').length
    const empty = heat.value.columns.filter(c => c.state === 'empty').length
    const parts: string[] = []
    if (filtered > 0) parts.push(`有 ${filtered} 章的场景都被筛掉了（无匹配）`)
    if (empty > 0) parts.push(`有 ${empty} 章是空章`)
    if (query.value.trim() && rowCount.value < heat.value.rows.length) {
        parts.push(`查找只显示 ${rowCount.value} / ${heat.value.rows.length} 个角色`)
    }

    return parts.join('；')
})

// ── 渲染用的列头 / 行（只含窗口里的；文案与样式在这里一次算好） ─────
interface RenderCol {
    col:       number
    column:    HeatmapColumn
    chapterId: string
    cls:       string
    no:        string
    badge:     string
    title:     string
}

interface RenderCell {
    col:       number
    chapterId: string
    text:      string
    cls:       string
    title:     string
    disabled:  boolean
    tabindex:  number
}

interface RenderRow {
    key:        string
    heatRow:    number
    viewRow:    number
    entityId:   string
    name:       string
    disambig:   string
    labelTitle: string
    cells:      RenderCell[]
}

const viewCols = computed<RenderCol[]>(() => {
    const cols = heat.value.columns
    const out: RenderCol[] = []
    for (let col = colsWindow.value.start; col < colsWindow.value.end; col++) {
        const column = cols[col]!
        out.push({
            col,
            column,
            chapterId: column.chapter.id,
            cls:       `is-${column.state}`,
            no:        `第${column.no}章`,
            badge:     columnBadge(column),
            title:     columnTitle(column),
        })
    }

    return out
})

function rowTitle(row: HeatmapRow): string {
    const { displayName, id, symbol } = row.entity
    const name = displayName.trim() || UNNAMED_CHARACTER
    const sym = symbol?.trim()

    return sym ? `${name} · ID ${id} · 符号 ${sym}` : `${name} · ID ${id}`
}

const gridRows = computed<RenderRow[]>(() => {
    const h = heat.value
    const stop = tabStop.value
    const cols = viewCols.value
    const out: RenderRow[] = []
    for (let viewRow = rowsWindow.value.start; viewRow < rowsWindow.value.end; viewRow++) {
        const heatRow = shownRows.value[viewRow]!
        const row = h.rows[heatRow]!
        const cells: RenderCell[] = []
        for (const { col, column } of cols) {
            const cell = heatmapCell(h, heatRow, col)
            const count = cell?.count ?? 0
            cells.push({
                col,
                chapterId: column.chapter.id,
                text:      cell ? String(count) : NO_DATA_MARK,
                cls:       cell ? count > 0 ? `is-l${heatLevel(count)}` : 'is-zero' : `is-${column.state}`,
                title:     cellTitle(row, column, cell),
                disabled:  count === 0,
                tabindex:  stop && stop.row === heatRow && stop.col === col ? 0 : -1,
            })
        }
        out.push({
            key:        row.entity.id,
            heatRow,
            viewRow,
            entityId:   row.entity.id,
            name:       row.entity.displayName.trim() || UNNAMED_CHARACTER,
            disambig:   row.disambig ? `（${row.disambig}）` : '',
            labelTitle: rowTitle(row),
            cells,
        })
    }

    return out
})
</script>

<template>
  <section
    ref="rootEl"
    class="hm"
    data-view="appearance-heatmap"
    :style="SIZE_VARS"
    aria-label="角色出场热度图"
  >
    <!-- 工具行：角色查找 -->
    <div class="hm-bar">
      <label class="hm-search">
        <i
          class="fa-solid fa-magnifying-glass"
          aria-hidden="true"
        />
        <input
          type="search"
          class="hm-search-input"
          :value="query"
          placeholder="名称 / ID / 符号"
          aria-label="查找角色"
          @input="onQueryInput"
        >
      </label>
      <button
        v-if="query"
        type="button"
        class="ink-btn ink-btn--sm"
        title="清空查找词"
        @click="query = ''"
      >
        清空
      </button>
      <span class="hm-count">
        角色 <span class="num">{{ rowCount }}</span><template v-if="rowCount !== heat.rows.length"> / <span class="num">{{ heat.rows.length }}</span></template>
        · 章节 <span class="num">{{ colCount }}</span>
      </span>
    </div>

    <!-- 图例（常驻） -->
    <div
      class="hm-legend"
      aria-label="图例"
    >
      <span class="hm-legend-cap">图例</span>
      <span class="hm-lg">
        <span
          class="hm-swatches"
          aria-hidden="true"
        >
          <span class="hm-swatch num is-l1">1</span>
          <span class="hm-swatch num is-l2">2</span>
          <span class="hm-swatch num is-l3">4</span>
          <span class="hm-swatch num is-l4">7+</span>
        </span>
        数字 = 该角色在本章<b>确认出场</b>的场景数
      </span>
      <span class="hm-lg"><span class="hm-swatch num is-zero">0</span>0 表示没有出场记录，不代表角色没有出场</span>
      <span class="hm-lg"><span class="hm-swatch num is-empty">—</span>空章（本章没有场景）</span>
      <span class="hm-lg"><span class="hm-swatch num is-filtered">—</span>无匹配（本章场景都被筛掉了）</span>
      <span class="hm-lg-hint">
        依据片段开头的出场锚点（appears），只统计角色；POV / 提及 / 间接指代 / 地点等非角色实体不计入。
        没标锚点的场景不计入，所以 0 不代表角色没有出场。
      </span>
    </div>

    <!-- 空态：逐条区分原因 -->
    <div
      v-if="emptyState"
      class="hm-state"
      role="status"
    >
      <i
        :class="emptyState.icon"
        aria-hidden="true"
      />
      <p>{{ emptyState.text }}</p>
      <p
        v-if="emptyState.sub"
        class="hm-state-sub"
      >
        {{ emptyState.sub }}
      </p>
    </div>

    <!-- 表格主体：单一滚动容器，表头 sticky top、角色名列 sticky left -->
    <div
      v-else
      class="hm-grid"
    >
      <p
        v-if="note"
        class="hm-note"
      >
        <i
          class="fa-solid fa-circle-info"
          aria-hidden="true"
        />{{ note }}
      </p>

      <div
        v-if="rowCount === 0"
        class="hm-state hm-state--inline"
        role="status"
      >
        <i
          class="fa-solid fa-magnifying-glass-minus"
          aria-hidden="true"
        />
        <p>没有找到名称、ID 或符号包含「{{ query.trim() }}」的角色</p>
      </div>

      <div
        v-else
        ref="scrollerEl"
        class="hm-scroller"
        role="grid"
        aria-label="角色 × 章节 · 确认出场的场景数"
        :aria-rowcount="rowCount + 1"
        :aria-colcount="colCount + 1"
        tabindex="-1"
        @scroll.passive="onScroll"
      >
        <div
          class="hm-canvas"
          :style="canvasStyle"
        >
          <!-- 表头行 -->
          <div
            class="hm-head"
            role="row"
          >
            <div
              class="hm-corner"
              role="columnheader"
              aria-colindex="1"
            >
              角色 \ 章节
            </div>
            <div
              class="hm-head-cells"
              :style="cellsMargin"
            >
              <div
                v-for="c in viewCols"
                :key="c.col"
                class="hm-hcell"
                :class="c.cls"
                role="columnheader"
                :aria-colindex="c.col + 2"
                :data-chapter-id="c.chapterId"
                :title="c.title"
                :aria-label="c.title"
              >
                <span class="hm-hno seal-font">{{ c.no }}</span>
                <span class="hm-hbadge">{{ c.badge }}</span>
              </div>
            </div>
          </div>

          <!-- 数据行：只渲染窗口里的行，位置由 viewRow 决定 -->
          <div
            class="hm-body"
            :style="bodyStyle"
          >
            <div
              v-for="r in gridRows"
              :key="r.key"
              class="hm-row"
              role="row"
              :aria-rowindex="r.viewRow + 2"
              :data-heat-row="r.heatRow"
              :style="{ top: `${r.viewRow * HEATMAP_ROW_H}px` }"
            >
              <div
                class="hm-label"
                role="rowheader"
                :data-entity-id="r.entityId"
                :title="r.labelTitle"
              >
                <span class="hm-name">{{ r.name }}</span>
                <span
                  v-if="r.disambig"
                  class="hm-dis"
                >{{ r.disambig }}</span>
              </div>
              <div
                class="hm-cells"
                :style="cellsMargin"
              >
                <div
                  v-for="cell in r.cells"
                  :key="cell.col"
                  class="hm-cellwrap"
                  role="gridcell"
                  :aria-colindex="cell.col + 2"
                  :aria-disabled="cell.disabled ? 'true' : undefined"
                  :title="cell.title"
                >
                  <button
                    type="button"
                    class="hm-cell"
                    :class="cell.cls"
                    :disabled="cell.disabled"
                    :tabindex="cell.tabindex"
                    :data-entity-id="r.entityId"
                    :data-chapter-id="cell.chapterId"
                    :aria-label="cell.title"
                    :title="cell.title"
                    @click="onCellClick($event, r.heatRow, cell.col)"
                    @keydown="onCellKeydown($event, r.heatRow, cell.col)"
                  >
                    <span class="num">{{ cell.text }}</span>
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- 命中场景弹层：选定后才进入正文 -->
    <div
      v-if="picker"
      ref="popEl"
      class="hm-pop"
      role="dialog"
      aria-label="确认出场的场景"
      :data-cell-entity="pickerRow?.entity.id"
      :data-cell-chapter="pickerColumn?.chapter.id"
      :style="popStyle"
      @keydown="onPopKeydown"
    >
      <div class="hm-pop-head">
        <span class="hm-pop-title">{{ pickerTitle }}</span>
        <button
          type="button"
          class="hm-pop-close"
          aria-label="关闭"
          title="关闭（Esc）"
          @click="closePicker(true)"
        >
          <i
            class="fa-solid fa-xmark"
            aria-hidden="true"
          />
        </button>
      </div>
      <div
        class="hm-pop-list"
        role="listbox"
        aria-label="选择要进入的场景"
      >
        <button
          v-for="(s, i) in pickerScenes"
          :key="s.id"
          type="button"
          role="option"
          class="hm-pop-item"
          :class="{ 'is-active': i === pickerActive }"
          :aria-selected="i === pickerActive"
          :tabindex="i === pickerActive ? 0 : -1"
          :data-scene-id="s.id"
          :title="sceneTitle(s)"
          @click="pick(s.id)"
          @focus="setActive(i)"
        >
          <span class="hm-pop-item-title">{{ sceneTitle(s) }}</span>
          <span class="hm-pop-item-sub num">{{ scenePlace(s) }}</span>
          <span
            v-if="s.summary"
            class="hm-pop-item-sum"
          >{{ s.summary }}</span>
        </button>
      </div>
      <p class="hm-pop-hint">
        ↑↓ 选择 · Enter 进入正文 · Esc 关闭
      </p>
    </div>
  </section>
</template>

<style scoped lang="scss">
// 尺寸（行高 / 表头高 / 首列宽 / 列宽）由脚本以 --hm-* 变量下发，这里只读不写
.hm {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  min-height: 0;
  color: var(--ink-main);
  font-size: 12.5px;
}

// ── 工具行 ──────────────────────────────────────────────
.hm-bar {
  display: flex;
  align-items: center;
  gap: 8px 12px;
  padding: 8px 16px;
  border-bottom: 1px solid var(--divider);
}

.hm-search {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;

  i {
    font-size: 11px;
    color: var(--ink-muted);
  }
}

.hm-search-input {
  width: 220px;
  height: 28px;
  padding: 0 8px;
  border: 1px solid var(--ui-border);
  border-radius: 7px;
  background: var(--input-bg);
  color: var(--ink-main);
  font-family: inherit;
  font-size: 12px;
  outline: none;
  transition: border-color 0.2s;

  &::placeholder {
    color: var(--ink-disabled);
  }

  &:focus {
    border-color: var(--ink-accent);
  }

  // 自带清除按钮在两套主题里都不好看，且不可达；查找词非空时工具行里有「清空」
  &::-webkit-search-decoration,
  &::-webkit-search-cancel-button {
    appearance: none;
    -webkit-appearance: none;
  }
}

.hm-count {
  margin-left: auto;
  color: var(--ink-muted);
  font-size: 11.5px;
  white-space: nowrap;

  .num {
    color: var(--ink-sec);
  }
}

// ── 图例 ────────────────────────────────────────────────
.hm-legend {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 5px 14px;
  padding: 7px 16px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--surface-1) 55%, transparent);
  font-size: 11.5px;
  color: var(--ink-sec);
}

.hm-legend-cap {
  color: var(--ink-muted);
  letter-spacing: 0.2em;
}

.hm-lg {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}

.hm-lg b {
  font-weight: 600;
  color: var(--ink-main);
}

.hm-lg-hint {
  flex-basis: 100%;
  font-size: 11px;
  line-height: 1.6;
  color: var(--ink-muted);
}

.hm-swatches {
  display: inline-flex;
  gap: 2px;
}

// 图例色块与格子同一套分档
.hm-swatch {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 20px;
  height: 18px;
  padding: 0 4px;
  border: 1px solid var(--divider);
  border-radius: 4px;
  font-size: 11px;
  line-height: 1;
  color: var(--ink-main);
}

// ── 空态 / 提示 ──────────────────────────────────────────
.hm-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 24px 16px;
  color: var(--ink-disabled);
  font-size: 13px;
  letter-spacing: 0.1em;
  text-align: center;

  i {
    font-size: 26px;
  }

  p {
    margin: 0;
  }
}

.hm-state--inline {
  flex: none;
  padding: 18px 16px;
  font-size: 12px;
}

.hm-state-sub {
  max-width: 520px;
  color: var(--ink-muted);
  font-size: 12px;
  line-height: 1.8;
  letter-spacing: 0.02em;
}

.hm-note {
  display: flex;
  align-items: flex-start;
  gap: 7px;
  flex-shrink: 0;
  padding: 6px 16px;
  border-bottom: 1px solid var(--divider);
  background: color-mix(in srgb, var(--ink-warning) 8%, transparent);
  font-size: 11.5px;
  line-height: 1.6;
  color: var(--ink-sec);

  i {
    margin-top: 3px;
    font-size: 11px;
    color: var(--ink-warning);
  }
}

// ── 表格 ────────────────────────────────────────────────
.hm-grid {
  position: relative;
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

// 单一滚动容器：横纵都在这里滚，sticky 表头与 sticky 首列才认同一个滚动口
.hm-scroller {
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow: auto;
  background: var(--editor-paper-bg);
  outline: none;
}

// 画布：宽度 = 首列 + 全部章节列（含空章 / 无匹配），高度 = 表头 + 全部行。
// 虚拟掉的行 / 列靠它撑出滚动条，篇幅如实
.hm-canvas {
  position: relative;
}

// 表头：sticky top；首列角 sticky top + left，层级最高
.hm-head {
  position: sticky;
  top: 0;
  z-index: 2;
  display: flex;
  height: var(--hm-header-h);
  background: var(--surface-solid);
  border-bottom: 1px solid var(--divider);
}

.hm-corner {
  position: sticky;
  left: 0;
  z-index: 3;
  flex: none;
  display: flex;
  align-items: center;
  width: var(--hm-label-w);
  padding: 0 12px;
  background: var(--surface-solid);
  border-right: 1px solid var(--divider);
  color: var(--ink-muted);
  font-size: 11px;
  letter-spacing: 0.2em;
  white-space: nowrap;
}

.hm-head-cells {
  display: flex;
  flex: none;
}

.hm-hcell {
  flex: none;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 2px;
  width: var(--hm-col-w);
  height: 100%;
  padding: 0 5px 6px;
  min-width: 0;
}

.hm-hno {
  font-size: 11px;
  letter-spacing: 0.18em; // 比标题印章字收一点，三位数的章号也放得下
  color: var(--ink-accent);
  white-space: nowrap;
}

.hm-hbadge {
  font-size: 11px;
  color: var(--ink-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

// 无数据的列：文字直接说明原因，不靠颜色
.hm-hcell.is-empty .hm-hbadge,
.hm-hcell.is-filtered .hm-hbadge {
  color: var(--ink-disabled);
}

// 数据行容器：绝对定位在表头下方，行各自按 viewRow 定位
.hm-body {
  position: absolute;
  left: 0;
  right: 0;
}

.hm-row {
  position: absolute;
  left: 0;
  right: 0;
  display: flex;
  height: var(--hm-row-h);
  border-bottom: 1px solid color-mix(in srgb, var(--divider) 60%, transparent);
}

// 角色名列：sticky left，实底盖住从底下滚过去的格子
.hm-label {
  position: sticky;
  left: 0;
  z-index: 1;
  flex: none;
  display: flex;
  align-items: center;
  gap: 5px;
  width: var(--hm-label-w);
  padding: 0 12px;
  min-width: 0;
  background: var(--surface-solid);
  border-right: 1px solid var(--divider);
}

.hm-name {
  font-size: 12.5px;
  color: var(--ink-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

// 重名区分后缀
.hm-dis {
  flex: none;
  font-size: 10.5px;
  color: var(--ink-muted);
  white-space: nowrap;
}

.hm-cells {
  display: flex;
  flex: none;
}

.hm-cellwrap {
  flex: none;
  width: var(--hm-col-w);
  height: 100%;
  padding: 2px;
}

// 格子：数字始终显示，深浅只是辅助
.hm-cell {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  height: 100%;
  padding: 0;
  border: 1px solid transparent;
  border-radius: 5px;
  background: transparent;
  color: var(--ink-main);
  font-family: inherit;
  font-size: 12px;
  cursor: pointer;
  transition: background-color 0.15s, border-color 0.15s;

  &.is-l1 {
    background: color-mix(in srgb, var(--ink-accent) 14%, transparent);
  }

  &.is-l2 {
    background: color-mix(in srgb, var(--ink-accent) 26%, transparent);
  }

  &.is-l3 {
    background: color-mix(in srgb, var(--ink-accent) 38%, transparent);
  }

  &.is-l4 {
    background: color-mix(in srgb, var(--ink-accent) 48%, transparent);
  }

  // 0：有命中场景、但没有这个角色的记录——数字弱化，但必须在
  &.is-zero {
    color: var(--ink-disabled);
    cursor: default;
  }

  // 空章：斜线纹
  &.is-empty {
    color: var(--ink-disabled);
    background: repeating-linear-gradient(
      135deg,
      color-mix(in srgb, var(--ink-muted) 22%, transparent) 0 1px,
      transparent 1px 6px
    );
  }

  // 无匹配：点纹（与空章的斜线纹区分，不只靠颜色）
  &.is-filtered {
    color: var(--ink-disabled);
    background: radial-gradient(
      color-mix(in srgb, var(--ink-muted) 30%, transparent) 1px,
      transparent 1.2px
    ) 0 0 / 6px 6px;
  }

  // 不可点的格子不拦鼠标：悬停提示由外层格子给出（WebKit 不给 disabled 控件弹 title）
  &:disabled {
    pointer-events: none;
  }

  &:not(:disabled):hover {
    border-color: var(--ui-border-hover);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -1px;
    border-color: var(--ink-accent);
  }
}

// ── 命中场景弹层 ─────────────────────────────────────────
.hm-pop {
  position: fixed;
  z-index: 50;
  display: flex;
  flex-direction: column;
  width: 280px;
  overflow: hidden;
  border: 1px solid var(--ui-border);
  border-radius: 10px;
  background: var(--popover-bg);
  box-shadow: var(--ui-shadow-modal);
}

.hm-pop-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
  padding: 7px 6px 7px 12px;
  border-bottom: 1px solid var(--divider);
}

.hm-pop-title {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  color: var(--ink-sec);
}

.hm-pop-close {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--ink-muted);
  font-size: 11px;
  cursor: pointer;

  &:hover,
  &:focus-visible {
    background: var(--surface-2);
    color: var(--ink-main);
    outline: none;
  }
}

.hm-pop-list {
  overflow-y: auto;
  padding: 4px;
}

.hm-pop-item {
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: 100%;
  padding: 7px 9px;
  border: 1px solid transparent;
  border-radius: 7px;
  background: transparent;
  color: var(--ink-main);
  font-family: inherit;
  text-align: left;
  cursor: pointer;

  // 高亮项跟随键盘 / 焦点，不依赖 hover
  &.is-active {
    background: var(--ink-accent-soft);
    border-color: color-mix(in srgb, var(--ink-accent) 45%, transparent);
  }

  &:focus-visible {
    outline: 2px solid var(--ink-accent);
    outline-offset: -2px;
  }
}

.hm-pop-item-title {
  font-size: 13px;
  font-weight: 600;
}

.hm-pop-item-sub {
  font-size: 11px;
  color: var(--ink-accent);
}

.hm-pop-item-sum {
  font-size: 11.5px;
  line-height: 1.6;
  color: var(--ink-muted);
  display: -webkit-box;
  -webkit-box-orient: vertical;
  -webkit-line-clamp: 2;
  line-clamp: 2;
  overflow: hidden;
}

.hm-pop-hint {
  flex-shrink: 0;
  padding: 6px 12px;
  border-top: 1px solid var(--divider);
  font-size: 11px;
  color: var(--ink-muted);
}
</style>

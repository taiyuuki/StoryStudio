// 场景设定表单状态 — 编辑器「场景设定」弹层与时间线卡片共用
//
// 这两处的表单实例都常驻（弹层关了不销毁、卡片保存后不收起），所以「表单显示
// 什么」既要跟着落盘值走，又不能冲掉作者填到一半的内容：
//   - 作者没动过 → 落盘值一刷新就跟随。同一场景被别处改了（时间线卡片改了
//     编辑器里这场的时间）、自己保存后索引重载带回归一化结果（清了年，月日随之
//     清空），表单都得跟上；否则显示着一份已经不存在的值，一点保存又写回去
//   - 作者动过   → 任何刷新都不覆盖。直到换了场景，或自己保存成功（markSaved）
// 「提交什么」的决策是纯函数，在 utils/sceneMetaForm。
import { reactive, watch } from 'vue'
import type { WatchSource } from 'vue'
import type { StoryTimeDto } from '@/api/backend'

export interface SceneMetaTarget {
    id:        string
    title:     string | null
    pov:       string | null
    mood:      string | null
    function?: string | null
    summary?:  string | null
    storyTime: StoryTimeDto | null
}

export interface SceneMetaForm {
    title:   string
    pov:     string
    mood:    string
    fn:      string
    summary: string

    // v-model.number 清空输入框给的是空串，不是 null
    year:  number | '' | null
    month: number | '' | null
    day:   number | '' | null

    // 历法标签 / 与上一场景的间隔
    anchor: string
    gap:    string
}

export function useSceneMetaForm(target: WatchSource<SceneMetaTarget>) {
    const form = reactive<SceneMetaForm>({
        title:   '',
        pov:     '',
        mood:    '',
        fn:      '',
        summary: '',
        year:    null,
        month:   null,
        day:     null,
        anchor:  '',
        gap:     '',
    })

    // 作者动过表单（输入、输入法组字）：之后落盘值再刷新也不回填，免得冲掉半截输入。
    // resetForm 回填期间 resetting 为 true：回填自身不算「动过」
    let touched = false
    let resetting = false

    function resetForm(t: SceneMetaTarget) {
        resetting = true
        form.title = t.title ?? ''
        form.pov = t.pov ?? ''
        form.mood = t.mood ?? ''
        form.fn = t.function ?? ''
        form.summary = t.summary ?? ''
        form.year = t.storyTime?.year ?? null
        form.month = t.storyTime?.month ?? null
        form.day = t.storyTime?.day ?? null
        form.anchor = t.storyTime?.anchor ?? ''
        form.gap = t.storyTime?.gap ?? ''
        resetting = false
        touched = false
    }

    watch(form, () => { if (!resetting) touched = true }, { flush: 'sync' })

    watch(
        target,
        (t, prev) => {
            if (!prev || t.id !== prev.id || !touched) resetForm(t)
        },
        { immediate: true },
    )

    /** 自己保存成功：表单重新视作「没动过」，索引刷新带回的落盘值会回填进来 */
    function markSaved(): void {
        touched = false
    }

    return { form, markSaved, isTouched: () => touched }
}

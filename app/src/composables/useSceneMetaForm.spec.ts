// 场景设定表单状态 — 「跟随落盘值」与「不覆盖作者输入」的边界
import { nextTick, ref } from 'vue'
import { describe, expect, it } from 'vitest'
import { type SceneMetaTarget, useSceneMetaForm } from '@/composables/useSceneMetaForm'

const stored = (over: Partial<SceneMetaTarget> = {}): SceneMetaTarget => ({
    id:        's',
    title:     '渡口',
    pov:       null,
    mood:      null,
    function:  null,
    summary:   null,
    storyTime: { year: 1023, month: 3, day: 2 },
    ...over,
})

async function setup(initial: SceneMetaTarget = stored()) {
    const target = ref<SceneMetaTarget>(initial)

    return { target, ...useSceneMetaForm(target) }
}

describe('useSceneMetaForm', () => {
    it('初始显示落盘值；没存的字段为空', () => {
        const { form } = useSceneMetaForm(ref(stored({
            pov:       'c_lin',
            storyTime: { anchor: '灵历3217年', gap: '3天' },
        })))

        expect(form.title).toBe('渡口')
        expect(form.pov).toBe('c_lin')
        expect(form.mood).toBe('')
        expect(form.fn).toBe('')
        expect(form.summary).toBe('')
        expect(form.year).toBeNull()
        expect(form.month).toBeNull()
        expect(form.day).toBeNull()
        expect(form.anchor).toBe('灵历3217年')
        expect(form.gap).toBe('3天')
    })

    it('没动过：同一场景的落盘值刷新就跟随', async() => {
        const { target, form } = await setup()

        target.value = stored({ storyTime: { year: 1030, month: 6 } })
        await nextTick()

        expect(form.year).toBe(1030)
        expect(form.month).toBe(6)
        expect(form.day).toBeNull()
    })

    it('动过：任何刷新都不覆盖输入，其余字段也保持原样', async() => {
        const { target, form, isTouched } = await setup()

        form.title = '渡口·草稿'
        expect(isTouched()).toBe(true)

        target.value = stored({ title: '别处改的标题', mood: '苍茫', storyTime: null })
        await nextTick()

        expect(form.title).toBe('渡口·草稿')
        expect(form.mood).toBe('')
        expect(form.year).toBe(1023)
    })

    it('跟随与回填本身不算「动过」：之后仍继续跟随', async() => {
        const { target, form, isTouched } = await setup()

        target.value = stored({ storyTime: { year: 1030 } })
        await nextTick()
        expect(isTouched()).toBe(false)

        target.value = stored({ storyTime: { year: 1031 } })
        await nextTick()
        expect(form.year).toBe(1031)
    })

    it('换了场景：动过也重置为新场景的值', async() => {
        const { target, form } = await setup()

        form.title = '渡口·草稿'
        target.value = stored({ id: 's2', title: '旧宅', storyTime: null })
        await nextTick()

        expect(form.title).toBe('旧宅')
        expect(form.year).toBeNull()
        expect(form.month).toBeNull()
    })

    it('保存成功后重新跟随：归一化结果回填（清了年，月日随之清空）', async() => {
        const { target, form, markSaved, isTouched } = await setup()

        form.year = ''
        expect(isTouched()).toBe(true)

        markSaved()
        expect(isTouched()).toBe(false)

        target.value = stored({ storyTime: null })
        await nextTick()

        expect(form.month).toBeNull()
        expect(form.day).toBeNull()
    })

    it('保存后没等索引刷新就继续输入：新输入不被回填冲掉', async() => {
        const { target, form, markSaved } = await setup()

        form.year = ''
        markSaved()
        form.gap = '3天'

        target.value = stored({ storyTime: null })
        await nextTick()

        expect(form.gap).toBe('3天')
        expect(form.year).toBe('')
    })
})

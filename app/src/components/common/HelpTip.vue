<script setup lang="ts">
import type { Placement } from 'element-plus'
import { ref } from 'vue'

// 说明气泡：面板 / 字段旁的解释文字收进一个感叹号图标，点击才弹出，不再常驻占位。
// 点击切换、点气泡外部关闭由 ElPopover 负责，展开时它会给图标挂上 aria-describedby
// 指向气泡；气泡是纯文本、焦点留在图标上，所以 Esc 在这里关。气泡 teleport 到
// body 下，不受面板 overflow 裁切。
// 用法：<HelpTip label="关于 xx 的说明">正文（可含 p / ul / code / b）</HelpTip>。
// 单测里只要模块图含本组件，就要 mock 掉 ElPopover 按需引入的三个样式入口
// （见 HelpTip.spec.ts 顶部），否则 Node 解析不了 .css。

// 默认的 preventOverflow 贴边 padding 为 0，气泡会紧贴窗口边缘；留一点余量
const POPPER_OPTIONS = { modifiers: [{ name: 'preventOverflow', options: { padding: 12 } }] }

withDefaults(defineProps<{

    /** 图标的无障碍名称：图标本身没有可读文字，读屏靠它知道这是什么的说明 */
    label?: string

    /** 气泡相对图标的方位；空间不够时 Popper 自动翻到另一侧 */
    placement?: Placement

    /** 气泡宽度（px） */
    width?: number
}>(), {
    label:     '查看说明',
    placement: 'bottom-start',
    width:     260,
})

const open = ref(false)
</script>

<template>
  <ElPopover
    v-model:visible="open"
    :placement="placement"
    :width="width"
    :persistent="false"
    :popper-options="POPPER_OPTIONS"
    :show-after="0"
    :hide-after="0"
    trigger="click"
    popper-class="helptip-popper"
  >
    <template #reference>
      <button
        type="button"
        class="helptip-btn"
        :class="{ 'is-open': open }"
        :aria-label="label"
        @keydown.esc.stop="open = false"
      >
        <i
          class="fa-solid fa-circle-exclamation"
          aria-hidden="true"
        />
      </button>
    </template>
    <div class="helptip-body">
      <slot />
    </div>
  </ElPopover>
</template>

<style scoped>
.helptip-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  border: none;
  border-radius: 50%;
  background: transparent;
  color: var(--ink-muted);
  font-size: 13px;
  line-height: 1;
  cursor: pointer;
  vertical-align: middle;
  transition: color 0.2s, background-color 0.2s;

  /* 展开态沿用悬停态：实心感叹号再用强调色会像报错徽标 */
  &:hover,
  &.is-open {
    background: var(--surface-2);
    color: var(--ink-main);
  }
}
</style>

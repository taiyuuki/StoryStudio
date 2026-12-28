<script setup lang="ts">

// 诊断规则管理 — 独立管理组件（桌面诊断面板工具区挂载）
//
// 数据来自后端 compiler_rules / set_compiler_rule：config/compiler.toml 的
// 真实合并语义（rules + severity_overrides + off），不另建规则引擎。
// 关闭/恢复成功后由组合式函数立即重编译，诊断列表同步新结果。

import { onMounted } from 'vue'
import { useCompilerRules } from '@/composables/useCompilerRules'

const { rules, loading, toggling, configError, load, setEnabled } = useCompilerRules()

// 按需加载：面板展开渲染时才拉取，不跟随应用启动
onMounted(() => { void load() })

const SEV_LABEL: Record<string, string> = {
    error:   '错误',
    warning: '警告',
    hint:    '提示',
    info:    '信息',
}

function sevLabel(sev: string): string {
    return SEV_LABEL[sev] ?? sev
}
</script>

<template>
  <div class="cr-panel">
    <!-- 读/写失败可见（损坏文件不会被覆盖，修好后重查即可） -->
    <div
      v-if="configError"
      class="cr-error"
    >
      <i class="fa-solid fa-triangle-exclamation" />
      <p>{{ configError }}</p>
      <button
        class="ink-btn ink-btn--sm"
        @click="load()"
      >
        重查
      </button>
    </div>

    <template v-else>
      <div class="cr-head">
        <span class="cr-title">项目级质检规则</span>
        <HelpTip label="关于质检规则的说明">
          <p>规则保存在 <code>config/compiler.toml</code>。关闭一条规则作用于<b>整个项目</b>——该类问题全项目都不再报告，包括当前尚未命中的；恢复后回到原有级别与覆盖设置。</p>
        </HelpTip>
      </div>

      <div
        v-if="loading && rules.length === 0"
        class="cr-loading"
      >
        读取规则中…
      </div>

      <div
        v-for="r in rules"
        :key="r.id"
        class="cr-rule"
        :class="{ 'is-off': r.severity === null }"
      >
        <div class="cr-info">
          <span class="cr-name">{{ r.name }}</span>
          <span class="cr-id">{{ r.id }}</span>
        </div>
        <div class="cr-ctrl">
          <span
            class="cr-sev"
            :class="`cr-sev--${r.severity ?? 'off'}`"
            :title="r.severity === null
              ? '已关闭（全项目不报告）'
              : r.overridden ? `已覆盖（默认 ${sevLabel(r.defaultSeverity)}）` : `默认 ${sevLabel(r.defaultSeverity)}`"
          >
            {{ r.severity === null ? '已关闭' : sevLabel(r.severity) }}
          </span>
          <span
            v-if="r.overridden && r.severity !== null"
            class="cr-override"
            title="级别来自项目配置覆盖（恢复时保留）"
          >覆盖</span>
          <button
            class="ink-btn ink-btn--sm"
            :disabled="toggling !== null"
            @click="setEnabled(r.id, r.severity === null)"
          >
            <i :class="toggling === r.id ? 'fa-solid fa-rotate fa-spin' : 'fa-solid fa-power-off'" />
            {{ r.severity === null ? '恢复' : '关闭' }}
          </button>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped lang="scss">
.cr-panel {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px;
  border: 1px solid var(--divider);
  border-radius: 10px;
  background: var(--surface-1);
}

.cr-error {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--state-warning) 10%, transparent);
  color: var(--state-warning);
  font-size: 12px;
  line-height: 1.6;

  i {
    margin-top: 3px;
    font-size: 13px;
  }

  p {
    flex: 1;
    min-width: 0;
    word-break: break-all;
  }

  .ink-btn {
    flex-shrink: 0;
  }
}

.cr-head {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: 18px;
}

.cr-title {
  font-size: 12.5px;
  color: var(--ink-main);
}

.cr-loading {
  padding: 16px 0;
  text-align: center;
  color: var(--ink-disabled);
  font-size: 12px;
}

.cr-rule {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 8px;
  background: var(--surface-2);

  &.is-off {
    opacity: 0.72;
  }
}

.cr-info {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: baseline;
  gap: 8px;
}

.cr-name {
  font-size: 12.5px;
  color: var(--ink-main);
}

.cr-id {
  font-size: 10.5px;
  color: var(--ink-muted);
  word-break: break-all;
}

.cr-ctrl {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.cr-sev {
  padding: 1px 7px;
  border-radius: 4px;
  font-size: 10.5px;

  &.cr-sev--error {
    background: color-mix(in srgb, var(--state-danger) 12%, transparent);
    color: var(--state-danger);
  }

  &.cr-sev--warning {
    background: color-mix(in srgb, var(--state-warning) 12%, transparent);
    color: var(--state-warning);
  }

  &.cr-sev--hint,
  &.cr-sev--info {
    background: color-mix(in srgb, var(--ink-muted) 12%, transparent);
    color: var(--ink-muted);
  }

  &.cr-sev--off {
    background: var(--surface-solid);
    color: var(--ink-disabled);
  }
}

.cr-override {
  font-size: 10.5px;
  color: var(--ink-accent);
}
</style>

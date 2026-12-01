<script setup lang="ts">
import { onMounted, ref } from "vue";
import {
  closeOutcome,
  describe,
  parseCloseAction,
  redact,
} from "./connection.js";
import type { ConnectionState } from "./connection.js";

/**
 * 连接页（P0 的壳）。ADR-0012 §5 要求原生 DOM 版在 Vue 壳接入后不再双轨维护，
 * 所以这里的判读逻辑仍全部来自 `connection.ts`——组件只负责把结论画出来。
 * 不在 Tauri 里时不假装连上了宿主：没有桥就说没有桥。
 */

/** Tauri 2 在窗口注入的内部调用通道；不在 Tauri 里时为 undefined。 */
interface TauriInternals {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
}

interface RawConnectionStatus {
  address: string;
  pid: number;
  instance_id: string;
  spawned_by_desktop: boolean;
  close_action: string;
}

function tauri(): TauriInternals | undefined {
  return (window as unknown as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
}

function toState(raw: RawConnectionStatus): ConnectionState {
  return {
    address: raw.address,
    pid: raw.pid,
    instanceId: raw.instance_id,
    spawnedByDesktop: raw.spawned_by_desktop,
    closeAction: parseCloseAction(raw.close_action),
  };
}

const state = ref("正在读取连接状态…");
const action = ref("—");

onMounted(async () => {
  const bridge = tauri();
  if (!bridge) {
    state.value = "未在桌面壳中运行：没有可用的本地控制面通道";
    action.value = "headless 预览不建立连接，也不读取任何凭据";
    return;
  }

  try {
    const raw = await bridge.invoke<RawConnectionStatus>("connection_status");
    const current = toState(raw);
    state.value = describe(current);
    action.value = closeOutcome(current).reason;
  } catch (error) {
    // 错误文本可能混入凭据，展示前统一脱敏。
    state.value = "连接失败";
    action.value = redact(error instanceof Error ? error.message : String(error));
  }
});
</script>

<template>
  <main class="page">
    <h1>bod 桌面宿主连接</h1>
    <section class="card">
      <p class="label">连接</p>
      <p id="state" class="mono">{{ state }}</p>
      <p class="label">关闭窗口时</p>
      <p id="action">{{ action }}</p>
    </section>
  </main>
</template>

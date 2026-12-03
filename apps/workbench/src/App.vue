<script setup lang="ts">
/**
 * 工作台壳。
 *
 * 连接页降级成顶部状态条：ADR-0012 §5 要求 Vue 壳接入宿主后不双轨维护两套界面状态，
 * 所以连接事实仍来自 `connection.ts` 的判读，只是不再占满一屏。
 *
 * 凭据只在这一层出现一次：`host_session` 的返回值直接进客户端闭包，不存 ref、
 * 不进 DOM、不进错误文案。界面拿不到密钥，也就没有「顺手渲染出来」的机会。
 */
import { onMounted, ref, shallowRef } from "vue";

import AssignmentScreen from "./screens/AssignmentScreen.vue";
import DecisionScreen from "./screens/DecisionScreen.vue";
import DeliverableScreen from "./screens/DeliverableScreen.vue";
import { SettingsScreen } from "./settings.js";
import type { DiagnosticPreview } from "./generated/api.js";
import { createClient, describeError } from "./api.js";
import type { HostClient } from "./api.js";
import { connectBridge } from "./bridge.js";
import type { RawConnectionStatus } from "./bridge.js";
import { closeOutcome, describe, parseCloseAction } from "./connection.js";
import type { ConnectionState } from "./connection.js";

type Phase = "loading" | "no-bridge" | "failed" | "ready";
type Tab = "assign" | "decisions" | "deliverables" | "settings";

const phase = ref<Phase>("loading");
const tab = ref<Tab>("assign");
const summary = ref("正在读取连接状态…");
const closeReason = ref("—");
const problem = ref("");
const client = shallowRef<HostClient | null>(null);

const tabs: { id: Tab; label: string }[] = [
  { id: "assign", label: "交办" },
  { id: "decisions", label: "待我决定" },
  { id: "deliverables", label: "交付物" },
  { id: "settings", label: "数据与连接" },
];

/** 预览是只读的：切换页面只拉一次 GET，没有任何上传按钮或自动外发。 */
const preview = shallowRef<DiagnosticPreview | null>(null);

async function selectTab(next: Tab) {
  tab.value = next;
  if (next !== "settings" || preview.value || problem.value) return;
  const current = client.value;
  if (!current) return;
  try {
    preview.value = await current.get<DiagnosticPreview>(
      "/api/v1/privacy/diagnostic-preview",
    );
  } catch (error) {
    problem.value = describeError(error);
  }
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

onMounted(async () => {
  // 桥接只经 `bridge.ts`：那条路上只有两条只读命令，业务写不从这里走。
  const bridge = connectBridge();
  if (!bridge) {
    phase.value = "no-bridge";
    summary.value = "未在桌面壳中运行：没有可用的本地控制面通道";
    closeReason.value = "headless 预览不建立连接，也不读取任何凭据";
    return;
  }

  try {
    const raw = await bridge.status();
    const current = toState(raw);
    summary.value = describe(current);
    closeReason.value = closeOutcome(current).reason;

    // 地址与密钥分两条命令取：`connection_status` 是给人看的，
    // `host_session` 只服务于 HTTP 调用。合成一条会让「展示」与「凭据」再也分不开。
    const session = await bridge.session();
    client.value = createClient({
      address: session.address,
      sessionKey: session.session_key,
    });
    phase.value = "ready";
  } catch (error) {
    phase.value = "failed";
    problem.value = describeError(error);
  }
});
</script>

<template>
  <main class="page">
    <header class="head">
      <h1>bod 工作台</h1>
      <p class="label">宿主</p>
      <p id="state" class="mono">{{ summary }}</p>
      <p id="action">{{ closeReason }}</p>
      <p v-if="problem" class="error" role="alert">{{ problem }}</p>
    </header>

    <nav class="tabs" aria-label="一级入口">
      <button
        v-for="item in tabs"
        :key="item.id"
        type="button"
        :class="{ active: tab === item.id }"
        @click="selectTab(item.id)"
      >
        {{ item.label }}
      </button>
    </nav>

    <template v-if="phase === 'ready'">
      <AssignmentScreen v-if="tab === 'assign' && client" :client="client" />
      <DecisionScreen v-else-if="tab === 'decisions' && client" :client="client" />
      <DeliverableScreen v-else-if="tab === 'deliverables' && client" :client="client" />
      <SettingsScreen v-else-if="tab === 'settings' && preview" :preview="preview" />
      <p v-else-if="tab === 'settings'" class="card inactive">正在读取诊断预览；本页只读取，不上传。</p>
    </template>
    <p v-else-if="phase === 'loading'" class="card inactive">正在连接宿主…</p>
    <p v-else class="card inactive">
      没有可用的宿主连接，因此不显示任何业务界面：本页不会在离线时假装数据是最新的。
    </p>
  </main>
</template>

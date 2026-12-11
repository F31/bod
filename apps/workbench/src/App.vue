<script setup lang="ts">
/**
 * 工作台壳。
 *
 * 连接页降级成顶部状态条：ADR-0012 §5 要求 Vue 壳接入宿主后不双轨维护两套界面状态，
 * 所以连接事实仍来自 `connection.ts` 的判读，只是不再占满一屏。
 *
 * 凭据只在这一层出现一次：`host_session` / `subject_session` 的返回值直接进客户端闭包，
 * 不存 ref、不进 DOM、不进错误文案。短期令牌在闭包里按到期时间重换，界面拿不到它。
 *
 * 一级入口与项目过滤由 URL 承载（`route.ts`）。三条边界写在那里，这里只负责执行：
 * 换入口或换项目 → 整块重建（旧实例卸载时作废在途，新实例从头装配）。
 */
import { computed, onMounted, onUnmounted, ref, shallowRef } from "vue";

import AssignmentScreen from "./screens/AssignmentScreen.vue";
import DecisionScreen from "./screens/DecisionScreen.vue";
import DeliverableScreen from "./screens/DeliverableScreen.vue";
import NodeScreen from "./screens/NodeScreen.vue";
import { SettingsScreen } from "./settings.js";
import type { DiagnosticPreview } from "./generated/api.js";
import { createClient, describeError } from "./api.js";
import type { HostClient } from "./api.js";
import { connectBridge } from "./bridge.js";
import type { RawConnectionStatus } from "./bridge.js";
import { closeOutcome, describe, parseCloseAction } from "./connection.js";
import type { ConnectionState } from "./connection.js";
import {
  DEFAULT_ENTRY,
  ENTRIES,
  ENTRY_LABELS,
  formatHash,
  parseHash,
  planRoute,
} from "./route.js";
import type { Entry, HashRoute, RouteNotice } from "./route.js";

type Phase = "loading" | "no-bridge" | "failed" | "ready";

const phase = ref<Phase>("loading");
const route = ref<HashRoute>({ entry: DEFAULT_ENTRY, project: "", target: "" });
/** 链接里说不通的地方（未知入口、被丢掉的定向）。必须显示：静默回落等于假装正常。 */
const notices = ref<RouteNotice[]>([]);
const summary = ref("正在读取连接状态…");
const closeReason = ref("—");
const problem = ref("");
const client = shallowRef<HostClient | null>(null);

/** 入口条从 `ENTRIES` 生成：标签只有 `route.ts` 一份，改一处不会有一句文案说错页面。 */
const tabs = ENTRIES.map((entry) => ({ id: entry, label: ENTRY_LABELS[entry] }));

/**
 * 屏组件的重建键。
 *
 * 只含入口与项目：换这两样必须整块重来（旧上下文的一切——列表、计数、选中、编辑中的
 * 表单——都不属于新上下文）。`target` 不进来：只换定向不该重发列表请求。
 */
const screenKey = computed(
  () => `${route.value.entry}:${route.value.project.trim()}`,
);

/** 预览是只读的：切换页面只拉一次 GET，没有任何上传按钮或自动外发。 */
const preview = shallowRef<DiagnosticPreview | null>(null);

/**
 * 应用一条路由。
 *
 * 写入用 `replaceState` 而不是改 `location.hash`：改 hash 会往历史里压一条，而这个壳
 * 只渲染当前状态、不实现「后退回到上一屏」，压进去的条目点回来就是一个本应用没画过的
 * 中间态。`replaceState` 也不触发 `hashchange`，于是没有「自己触发自己」的回环。
 */
function navigate(next: HashRoute): void {
  const plan = planRoute(route.value, next);
  if (!plan.remount && !plan.targetChanged) {
    return;
  }
  route.value = next;
  notices.value = [];
  const hash = formatHash(next);
  if (window.location.hash === hash) {
    return;
  }
  try {
    window.history.replaceState(null, "", hash);
  } catch {
    // 某些 WebView 对自定义协议（`tauri://` 之类）的 history 写入会抛 SecurityError。
    // 退回改 hash：代价是多一条历史项，但「定位不写进地址栏」不值得为它断掉功能。
    window.location.hash = hash;
  }
}

/** 地址栏被外部改动（或从别人分享的链接进来）：照它说的装配；修不修由 `parseHash` 决定。 */
function applyHash(raw: string): void {
  const parsed = parseHash(raw);
  notices.value = parsed.notices;
  route.value = parsed.route;
}

async function selectTab(entry: Entry): Promise<void> {
  // 换入口保留项目过滤（用户在跟踪同一个项目），丢掉定向（那是另一屏的对象）。
  navigate({ entry, project: route.value.project, target: "" });

  if (entry !== "settings" || preview.value || problem.value) return;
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

/** 短期主体令牌：有效期 ≤10 分钟，提前 30 秒换；令牌只在闭包里。 */
function subjectTokenProvider(
  bridge: NonNullable<ReturnType<typeof connectBridge>>,
): () => Promise<string | null> {
  let cached: { token: string; expires_at_ms: number } | null = null;
  return async () => {
    if (cached && Date.now() < cached.expires_at_ms - 30_000) {
      return cached.token;
    }
    const minted = await bridge.subjectSession();
    cached = minted
      ? { token: minted.token, expires_at_ms: minted.expires_at_ms }
      : null;
    return cached?.token ?? null;
  };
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

function handleHashChange(): void {
  applyHash(window.location.hash);
}

onMounted(async () => {
  // 先认地址栏，再连宿主：坏链接与连不上是两件事，各说各的。
  applyHash(window.location.hash);
  window.addEventListener("hashchange", handleHashChange);

  // 桥接只经 `bridge.ts`：那条路上只有三条只读命令，业务写不从这里走。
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
    const subjectToken = subjectTokenProvider(bridge);
    // 有长期凭据就在启动时换一次：换不到要当场报错，不静默退回宿主账户。
    await subjectToken();
    client.value = createClient({
      address: session.address,
      sessionKey: session.session_key,
      subjectToken,
    });
    phase.value = "ready";
  } catch (error) {
    phase.value = "failed";
    problem.value = describeError(error);
  }
});

onUnmounted(() => {
  window.removeEventListener("hashchange", handleHashChange);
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
        :class="{ active: route.entry === item.id }"
        @click="selectTab(item.id)"
      >
        {{ item.label }}
      </button>
    </nav>

    <p v-for="notice in notices" :key="notice.code" class="notice" role="status">
      {{ notice.text }}
    </p>

    <template v-if="phase === 'ready'">
      <AssignmentScreen
        v-if="route.entry === 'assign' && client"
        :key="screenKey"
        :client="client"
        :initial-project="route.project"
      />
      <DecisionScreen
        v-else-if="route.entry === 'decisions' && client"
        :key="screenKey"
        :client="client"
        :initial-project="route.project"
        :target="route.target"
      />
      <DeliverableScreen
        v-else-if="route.entry === 'deliverables' && client"
        :key="screenKey"
        :client="client"
        :initial-project="route.project"
        :target="route.target"
      />
      <NodeScreen v-else-if="route.entry === 'nodes' && client" :key="screenKey" :client="client" />
      <SettingsScreen
        v-else-if="route.entry === 'settings' && preview"
        :preview="preview"
        :client="client"
      />
      <p v-else-if="route.entry === 'settings'" class="card inactive">
        正在读取诊断预览；本页只读取，不上传。
      </p>
    </template>
    <p v-else-if="phase === 'loading'" class="card inactive">正在连接宿主…</p>
    <p v-else class="card inactive">
      没有可用的宿主连接，因此不显示任何业务界面：本页不会在离线时假装数据是最新的。
    </p>
  </main>
</template>

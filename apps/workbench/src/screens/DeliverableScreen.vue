<script setup lang="ts">
/**
 * 屏幕 3.3–3.4「交付物详情」。
 *
 * 列表 → 选中 → 详情（每个可见目标一张卡：分发 / 验证 / 现场三行分列）→ 更正时间线。
 * 判断全在 `screen33.ts`，这里只做状态与画法。
 *
 * 三处刻意的省略，都是为了不撒谎：
 * 1. 不合成「一个状态」：外部已执行、现场仍是旧版，这三件事同时成立，任何单一状态码都会说谎。
 * 2. 不给「客户已使用」：本仓没有客户验收回执的来源，现场未生效时更不许给。
 * 3. 详情读不到（404）时说「看不见或不存在」，不用列表里的旧结论顶着——那是缓存冒充事实。
 */
import { computed, onMounted, onUnmounted, ref, watch } from "vue";

import { describeError } from "../api.js";
import type { HostClient } from "../api.js";
import { createLatest } from "../latest.js";
import { decideListLoad } from "../listview.js";
import { locateTarget } from "../route.js";
import { planResync, toVisibility } from "../pull.js";
import type { Visibility } from "../pull.js";
import type { LoadOutcome } from "../listview.js";
import {
  deliverableRow,
  emptyDeliverables,
  reconciliationRows,
  targetCards,
  timelineRows,
} from "../screen33.js";
import { describeEvidenceStamp, evidenceSummary } from "../evidence.js";
import type {
  DeliverableDetail,
  DeliverableItem,
  DeliverableList,
  DeliveryTrackingView,
} from "../generated/api.js";

const props = defineProps<{
  client: HostClient;
  /** 链接带来的项目过滤。只在挂载时读一次：换项目由 `App.vue` 整块重建本屏。 */
  initialProject?: string;
  /** 链接指向的条目。只在**已取回的可见列表**里定位，找不到不为它单独请求。 */
  target?: string;
}>();

/** 输入框里的项目；只有在点「刷新列表」时才成为 `committed`。 */
const projectId = ref(props.initialProject?.trim() ?? "");
/** 列表真正对应的项目。「当前视图」指的是它，不是输入框。 */
const committedProject = ref("");
const items = ref<DeliverableItem[]>([]);
const total = ref(0);
const loading = ref(false);
const detailLoading = ref(false);
const error = ref("");
const detailError = ref("");
const selectedTrackingId = ref<string | null>(null);
const detail = ref<DeliverableDetail | null>(null);
/**
 * 证据时间线。详情 DTO（`/workbench/deliverables/{id}`）里没有这一项，
 * 要读只能走 `/delivery-tracking/{id}`——那是宿主裁过披露范围的形状：
 * 客户协作者会拿到 `restricted` 的证据戳，界面照它的说法写，不自己补细节。
 */
const evidenceRows = ref<{ key: string; text: string; unknown: boolean }[]>([]);
const evidenceNote = ref("");

/** 列表与详情各一个作废器：刷新列表不该让「点开某一行」的结果失效，反之亦然。 */
const latestList = createLatest();
const latestDetail = createLatest();
const latestEvidence = createLatest();

const pendingProject = computed(
  () => projectId.value.trim() !== committedProject.value,
);

const viewRows = computed(() =>
  items.value.map((item) => ({ item, row: deliverableRow(item) })),
);
const cards = computed(() => (detail.value ? targetCards(detail.value) : []));
const timeline = computed(() => (detail.value ? timelineRows(detail.value) : []));
const reconciliation = computed(() =>
  detail.value ? reconciliationRows(detail.value) : [],
);

async function load(): Promise<LoadOutcome> {
  const next = projectId.value.trim();
  loading.value = true;
  const query = next ? `?project_id=${encodeURIComponent(next)}` : "";

  const outcome = await latestList.run(() =>
    props.client.get<DeliverableList>(`/api/v1/workbench/deliverables${query}`),
  );

  // 三态怎么落、选中要不要清，全在 `decideListLoad` 里定：这里只做赋值。
  const decision = decideListLoad<DeliverableItem>({
    outcome,
    next,
    committed: committedProject.value,
    selection: selectedTrackingId.value,
    idOf: (item) => item.tracking_id,
  });

  if (decision.write === "none") {
    // 更新的那次刷新已经接手：列表、总数、错误、loading 都不许动。
    return decision.outcome;
  }

  loading.value = false;
  if (decision.write === "error") {
    // 失败时列表还是上一份，「当前视图」也不跟着输入框变。
    error.value = describeError(decision.error);
    return decision.outcome;
  }

  error.value = "";
  if (decision.commit.projectChanged) {
    // 换项目：在途详情请求作废，否则它落回时会写进现在这个视图。
    latestDetail.cancel();
    latestEvidence.cancel();
    detailLoading.value = false;
  }
  if (decision.commit.projectChanged || decision.commit.selectionGone) {
    // 选中项不再属于当前视图，详情与它的错误一起清。
    // （只清详情不清错误，界面会留着一张「读不到详情」的卡片，而那一行已经没人选中了。）
    selectedTrackingId.value = null;
    detail.value = null;
    detailError.value = "";
  }

  committedProject.value = decision.commit.committedProject;
  items.value = decision.commit.items;
  total.value = decision.commit.total;
  return decision.outcome;
}

async function select(item: DeliverableItem): Promise<void> {
  selectedTrackingId.value = item.tracking_id;
  detail.value = null;
  detailError.value = "";
  detailLoading.value = true;
  evidenceRows.value = [];
  evidenceNote.value = "";

  const outcome = await latestDetail.run(() =>
    props.client.get<DeliverableDetail>(
      `/api/v1/workbench/deliverables/${encodeURIComponent(item.tracking_id)}`,
    ),
  );

  if (outcome.state === "stale") {
    // 期间换过项目、或点了另一条：这条详情已经不属于现在的视图。
    return;
  }

  detailLoading.value = false;
  if (outcome.state === "failed") {
    // 404 的两种含义（不存在 / 你看不到）在界面上不区分：宿主同答就是为了不泄漏存在性。
    detailError.value = describeError(outcome.error);
    return;
  }
  detail.value = outcome.value;

  // 证据单独取一次。取不到就写「读不到」——「没有证据」是结论，「读不到」是可以再试的
  // 状态，两者混用会让一次网络失败看起来像一次干净的历史。
  const stamps = await latestEvidence.run(() =>
    props.client.get<DeliveryTrackingView>(
      `/api/v1/delivery-tracking/${encodeURIComponent(item.tracking_id)}`,
    ),
  );
  if (stamps.state === "stale") {
    return;
  }
  if (stamps.state === "failed") {
    evidenceNote.value =
      "证据时间线读不到（宿主没有返回这份数据）：这不等于没有证据";
    return;
  }
  evidenceRows.value = stamps.value.evidence.map((stamp) => {
    const line = describeEvidenceStamp(stamp);
    return { key: stamp.revision, text: line.text, unknown: line.unknown };
  });
  evidenceNote.value = evidenceSummary(stamps.value.evidence);
}

/** 链接定向的结论：找不到时说清是「不在当前可见列表」，而不是「不存在」。 */
const targetNotice = ref("");

/**
 * 按链接选中某一行。
 *
 * 命中才请求详情——那一行本来就在宿主按当前授权筛过的列表里；未命中时**什么都不发**。
 * 单独 GET 一个不在列表里的 id 会让宿主回答「它存在吗」，而 404 的两种含义在界面上
 * 故意不区分，正是为了不泄露存在性。
 */
function applyTarget(): void {
  const located = locateTarget(
    items.value,
    props.target ?? "",
    (item) => item.tracking_id,
    "deliverables",
  );
  if (located.kind === "hit") {
    targetNotice.value = "";
    void select(located.item);
  } else if (located.kind === "miss") {
    targetNotice.value = located.text;
  }
}

/**
 * 上一次看到的可见性。与待决页同一条规则：只在 `hidden → visible` 时同步，
 * 切走时不发请求。
 */
let visibility: Visibility = "visible";

/**
 * 回前台同步。列表重新请求、详情**不**自动重取：详情是用户点开的某一条，
 * 不是「当前授权下应该看到什么」的投影，重取它会让界面在用户回来时突然换一份内容。
 */
function handleVisibilityChange(): void {
  const next = toVisibility(document.visibilityState);
  const plan = planResync(visibility, next);
  visibility = next;
  if (plan === "reload") {
    void load();
  }
}

onMounted(async () => {
  visibility = toVisibility(document.visibilityState);
  document.addEventListener("visibilitychange", handleVisibilityChange);
  await load();
  applyTarget();
});

// 地址栏被改成另一条（入口与项目都没变）时重新定位；换项目会走到整块重建。
watch(
  () => props.target,
  () => {
    if (!loading.value) {
      applyTarget();
    }
  },
);

// 切走这一屏后落回的响应没有读者：作废它们。
onUnmounted(() => {
  document.removeEventListener("visibilitychange", handleVisibilityChange);
  latestList.cancel();
  latestDetail.cancel();
  latestEvidence.cancel();
});
</script>

<template>
  <section class="stack">
    <article class="card">
      <h2>交付物</h2>
      <p class="hint">
        一行一个可见目标（客户 / 环境 / 部署单元），不是一行一个跟踪项：
        同一制品发给两个客户时，两边的验收与回执各自独立。
      </p>

      <div class="grid">
        <label>
          项目过滤（留空看全部可见项目）
          <input v-model="projectId" type="text" placeholder="project-1" />
        </label>
        <div class="refresh">
          <button type="button" :disabled="loading" @click="load">
            {{ loading ? "读取中…" : "同步列表" }}
          </button>
          <span class="hint">共 {{ total }} 行</span>
          <span id="committed-project" class="hint">
            当前视图：{{ committedProject || "全部可见项目" }}
            <template v-if="pendingProject">
              · 输入已改成「{{ projectId.trim() }}」，{{
                loading ? "正在切换…" : "点刷新才切换"
              }}
            </template>
          </span>
        </div>
      </div>

      <p v-if="error" class="error" role="alert">{{ error }}</p>

      <p v-if="!loading && viewRows.length === 0" class="inactive-note">
        {{ emptyDeliverables(committedProject.length > 0) }}
      </p>

      <ul v-else class="deliverables">
        <li
          v-for="entry in viewRows"
          :key="`${entry.row.trackingId}:${entry.row.customerId}:${entry.row.environment}:${entry.row.deploymentUnit}`"
        >
          <button
            type="button"
            class="deliverable-row"
            :class="{ active: entry.row.trackingId === selectedTrackingId }"
            @click="select(entry.item)"
          >
            <span class="badge">{{ entry.row.verdictLabel }}</span>
            <span class="mono">{{ entry.row.customerId }} / {{ entry.row.environment }} / {{ entry.row.deploymentUnit }}</span>
            <span class="mono">{{ entry.row.trackingId }}</span>
            <span v-if="entry.row.reason" class="summary">{{ entry.row.reason }}</span>
          </button>
        </li>
      </ul>

      <p v-if="targetNotice" class="notice" role="status">{{ targetNotice }}</p>
    </article>

    <article v-if="detailLoading" class="card inactive">正在读取详情…</article>
    <article v-else-if="detailError" class="card">
      <h2>读不到详情</h2>
      <p class="error" role="alert">{{ detailError }}</p>
      <p class="hint">
        看不见与不存在在这里同答：没有这份数据时，界面不会拿列表里的旧结论顶着。
      </p>
    </article>

    <article v-else-if="detail" class="card">
      <h2>目标详情</h2>
      <p class="hint">
        跟踪项 <span class="mono">{{ detail.tracking_id }}</span> ·
        项目 <span class="mono">{{ detail.project_id }}</span> ·
        版本 <span class="mono">{{ detail.version }}</span> ·
        负责人 {{ detail.owner || "（未指派：不假装有人负责）" }}
      </p>

      <section v-for="card in cards" :key="`${card.customerId}:${card.environment}:${card.deploymentUnit}`" class="target">
        <header class="target-head">
          <strong class="mono">{{ card.customerId }} / {{ card.environment }} / {{ card.deploymentUnit }}</strong>
          <span class="badge">{{ card.verdict }}</span>
        </header>
        <p v-if="card.reason" class="hint">{{ card.reason }}</p>
        <p class="hint mono">{{ card.artifact }}</p>

        <ul class="states">
          <li v-for="line in card.lines" :key="line.key" :class="['state', line.tone]">
            <span class="state-title">{{ line.title }}</span>
            <span>{{ line.text }}</span>
          </li>
        </ul>

        <p class="claim">{{ card.claimNote }}</p>
        <p class="hint">客户签收：{{ card.acceptance }}</p>
        <p class="hint">附件：{{ card.attachments }}</p>
      </section>

      <h3>证据时间线</h3>
      <p class="hint">{{ evidenceNote }}</p>
      <ul v-if="evidenceRows.length > 0" class="reconciliation">
        <li
          v-for="row in evidenceRows"
          :key="row.key"
          :class="{ unknown: row.unknown }"
          :data-unknown="row.unknown ? 'true' : null"
        >
          {{ row.text }}
        </li>
      </ul>

      <h3>更正时间线</h3>
      <p v-if="timeline.length === 0" class="inactive-note">
        没有更正记录：这条交付判定自受理以来没有被撤回或替代。
      </p>
      <ol v-else class="timeline">
        <li v-for="entry in timeline" :key="entry.correctionId" :class="['entry', entry.applicability]">
          <div class="entry-head">
            <span class="badge">{{ entry.operation }}</span>
            <span class="mono">{{ entry.decidedAt }}</span>
            <span class="mono">{{ entry.correctionId }}</span>
            <span class="applicability">{{ entry.applicabilityNote }}</span>
          </div>
          <p>{{ entry.reason }}</p>
          <p class="hint mono">{{ entry.versionNote }}</p>
          <p class="hint">影响：{{ entry.affected }}</p>
          <p v-if="entry.replacement" class="hint mono">替代草稿：{{ entry.replacement }}</p>
        </li>
      </ol>

      <h3>待对账</h3>
      <ul class="reconciliation">
        <li v-for="note in reconciliation" :key="note">{{ note }}</li>
      </ul>
    </article>
  </section>
</template>

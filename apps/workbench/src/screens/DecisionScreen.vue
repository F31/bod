<script setup lang="ts">
/**
 * 屏幕 3.2「待我决定」。
 *
 * 列表 → 选中 → 提交前看决定与影响 → 提交。判断全在 `screen32.ts`，这里只做状态与画法。
 *
 * 两处刻意的省略，都是为了不撒谎：
 * 1. 动作码照宿主给的列出来，但只有 `observe` 会渲染成可提交——决策入口只派发它。
 *    其余动作写清去哪个环节，而不是给一个点了必然 422 的按钮。
 * 2. 修订冲突（409）不当成失败：刷新列表、提示按新修订重来。冲突说明这条待决在你
 *    打开之后被改过，把旧修订硬写进去才是错的。
 */
import { computed, onMounted, onUnmounted, reactive, ref, watch } from "vue";

import { ApiError, describeError, newIdempotencyKey } from "../api.js";
import type { HostClient } from "../api.js";
import { createLatest } from "../latest.js";
import { decideListLoad } from "../listview.js";
import { locateTarget } from "../route.js";
import {
  REMOVED_NOTE,
  describeLastSync,
  describeSync,
  diffRows,
  planResync,
  toVisibility,
} from "../pull.js";
import type { Visibility } from "../pull.js";
import type { LoadOutcome } from "../listview.js";
import {
  actionOptions,
  buildDecisionSubmission,
  decisionRow,
  describeDecisionReceipt,
  describeImpact,
  emptyDecisions,
  isRevisionConflict,
  noActionNote,
  submittableActions,
} from "../screen32.js";
import type { DecisionForm } from "../screen32.js";
import type {
  DecisionItem,
  DecisionList,
  WorkbenchDecisionResponse,
} from "../generated/api.js";

const props = defineProps<{
  client: HostClient;
  /** 链接带来的项目过滤。只在挂载时读一次：换项目由 `App.vue` 整块重建本屏。 */
  initialProject?: string;
  /** 链接指向的条目。只在**已取回的可见列表**里定位，不为它单独发请求。 */
  target?: string;
}>();

/** 输入框里的项目；只有在点「刷新列表」时才成为 `committed`。 */
const projectId = ref(props.initialProject?.trim() ?? "");
/** 列表真正对应的项目。界面上「当前视图」指的就是它，不是输入框。 */
const committedProject = ref("");
const items = ref<DecisionItem[]>([]);
const total = ref(0);
const loading = ref(false);
const busy = ref(false);
const error = ref("");
const notice = ref("");
const conflict = ref("");

/**
 * 列表请求的作废器。切项目时宁可丢弃旧响应，也不能让它覆盖新项目的列表：
 * 「过滤框写着 b、列表是 a 的数据」比报错更难发现。
 */
const latestList = createLatest();

const pendingProject = computed(
  () => projectId.value.trim() !== committedProject.value,
);

const selectedId = ref<string | null>(null);
const receipt = ref<WorkbenchDecisionResponse | null>(null);
const key = ref("");

/**
 * 拉模式的同步状态。
 *
 * `lastSyncedAt` 为 `null` 表示还没同步过；`syncReport` 只在**第二次及以后**的
 * 同步里给，首次载入报「新增 N 条」会让用户以为队列刚才长出了东西。
 */
const lastSyncedAt = ref<number | null>(null);
const syncedAtLabel = ref("尚未同步");
const syncReport = ref("");
const syncNote = ref("");

/** 上一次看到的可见性。回前台同步靠它区分「回到本页」与「离开本页」。 */
let visibility: Visibility = "visible";

const form = reactive<DecisionForm>({
  action: "observe",
  note: "",
  observedAt: "",
  digest: "",
  revision: "",
  artifactRevision: "",
});

const selected = computed(
  () => items.value.find((item) => item.id === selectedId.value) ?? null,
);

/** 列表行一次算好：模板里反复调 `decisionRow` 会在每次渲染重建一遍对象。 */
const viewRows = computed(() =>
  items.value.map((item) => ({ item, row: decisionRow(item) })),
);

const selectedRow = computed(() => (selected.value ? decisionRow(selected.value) : null));

/** 选中项的动作，含不可在本屏提交的那些（要展示原因）。 */
const options = computed(() => (selected.value ? actionOptions(selected.value) : []));

/** 当前选中的动作能不能在本屏提交。不能时按钮禁用并展示原因。 */
const canSubmit = computed(() => {
  const item = selected.value;
  if (!item) {
    return false;
  }
  return submittableActions(item).some((option) => option.code === form.action);
});

const impact = computed(() =>
  selected.value ? describeImpact(selected.value, form.action) : "",
);

/** 改表单就换新键：同一次「重试」才该落回同一次受理。 */
watch(form, () => {
  key.value = "";
}, { deep: true });

async function load(): Promise<LoadOutcome> {
  const next = projectId.value.trim();
  loading.value = true;
  const query = next ? `?project_id=${encodeURIComponent(next)}` : "";

  const outcome = await latestList.run(() =>
    props.client.get<DecisionList>(`/api/v1/workbench/decisions${query}`),
  );

  // 三态怎么落、选中要不要清，全在 `decideListLoad` 里定：这里只做赋值。
  // 判断搬出去以后，「丢弃 / 报错 / 提交」三者的互斥有 `listview.test.ts` 守着。
  const decision = decideListLoad<DecisionItem>({
    outcome,
    next,
    committed: committedProject.value,
    selection: selectedId.value,
    idOf: (item) => item.id,
  });

  if (decision.write === "none") {
    // 已经有人刷新过更新的项目：列表、总数、错误、loading 一律不动。
    // 连 `loading = false` 都不能写——那会把新请求的「读取中」提前关掉。
    return decision.outcome;
  }

  loading.value = false;
  if (decision.write === "error") {
    // 失败时列表还是上一份，「当前视图」也不跟着输入框变。
    error.value = describeError(decision.error);
    return decision.outcome;
  }

  error.value = "";
  // 先比再写：diff 的「前一份」只能是这份数据被替换之前的列表。
  const diff = diffRows(
    items.value,
    decision.commit.items,
    (item) => item.id,
    (item) =>
      [
        item.expected_revision,
        item.summary,
        item.revision ?? "",
        item.required_decision,
      ].join("\u0000"),
  );
  const firstSync = lastSyncedAt.value === null;
  lastSyncedAt.value = Date.now();
  syncedAtLabel.value = describeLastSync(lastSyncedAt.value, lastSyncedAt.value);
  // 首次是「载入」不是「同步」：这时报「新增 N 条」会让人以为队列刚才长出了东西。
  syncReport.value = firstSync ? "" : describeSync(diff);
  syncNote.value = diff.removed.length > 0 ? REMOVED_NOTE : "";
  // 「当前视图」描述的是**数据**，不是意图：只有数据真的落回才改它。
  committedProject.value = decision.commit.committedProject;
  items.value = decision.commit.items;
  total.value = decision.commit.total;
  // 选中项还在就留着：修订由 `selected` 现取，界面不会拿旧修订去提交。
  if (decision.commit.selectionGone) {
    selectedId.value = null;
  }
  return decision.outcome;
}

function select(item: DecisionItem): void {
  selectedId.value = item.id;
  const first = submittableActions(item).at(0) ?? actionOptions(item).at(0);
  form.action = first?.code ?? "";
  form.note = "";
  form.digest = "";
  form.revision = "";
  form.artifactRevision = "";
  // 「什么时候看到的」默认取当下，可改：补证时刻不是宿主收文时刻。
  form.observedAt = new Date().toISOString();
  key.value = "";
  receipt.value = null;
  error.value = "";
  notice.value = "";
  conflict.value = "";
}

async function submit(): Promise<void> {
  const item = selected.value;
  if (!item) {
    return;
  }
  if (key.value === "") {
    key.value = newIdempotencyKey("decide");
  }
  const built = buildDecisionSubmission(item, form, key.value);
  if (!built.ok) {
    error.value = built.error;
    return;
  }

  busy.value = true;
  error.value = "";
  notice.value = "";
  conflict.value = "";
  try {
    const response = await props.client.post<WorkbenchDecisionResponse>(
      `/api/v1/workbench/decisions/${encodeURIComponent(item.id)}`,
      built.value,
    );
    receipt.value = response;
    // 成功即消费掉这个键：再点一次是「又一次决定」，不是「重试」。
    key.value = "";
    const refreshed = await load();
    const receiptText = describeDecisionReceipt(response);
    if (refreshed === "stale") {
      // 提交期间有人刷了别的项目：本条去向不能拿旧列表推。
      notice.value = `${receiptText} · 期间列表被另一次刷新取代，本条去向以下次列表为准`;
    } else if (refreshed === "failed") {
      notice.value = `${receiptText} · 列表刷新失败，本条是否仍在列表未知`;
    } else {
      const still = items.value.some((entry) => entry.id === item.id);
      notice.value = `${receiptText} · ${
        still ? "该条仍在列表（还有别的缺口未闭合）" : "该条已离开列表"
      }`;
    }
  } catch (err) {
    if (isRevisionConflict(err)) {
      // 409 不是「保存失败请重试」：这条待决在打开之后被改过。
      // 旧修订不能硬写，所以清键、刷新、按新修订重新决定。
      key.value = "";
      receipt.value = null;
      const code = err instanceof ApiError ? err.code : "BOD_REVISION_CONFLICT";
      const refreshed = await load();
      conflict.value =
        `${code}：这条待决在你打开之后被改过。` +
        (refreshed === "fresh"
          ? "列表已刷新，请按新摘要重新决定。"
          : "列表刷新没有落地（期间有更新的刷新，或刷新失败），请手动刷新后再按新摘要决定。");
      return;
    }
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

/** 链接定向的结论：找不到时说清是「不在当前可见列表」，而不是「不存在」。 */
const targetNotice = ref("");

/**
 * 按链接选中某一条。
 *
 * 只在 `items` 里找，不额外请求：单独 GET 一次 `/{id}` 会让宿主回答「这个 id 存在吗」，
 * 而那正是越权信息的出口。列表是宿主按当前授权筛过的，找不到就只等于「看不到」。
 */
function applyTarget(): void {
  const located = locateTarget(
    items.value,
    props.target ?? "",
    (item) => item.id,
    "decisions",
  );
  if (located.kind === "hit") {
    targetNotice.value = "";
    select(located.item);
  } else if (located.kind === "miss") {
    targetNotice.value = located.text;
  }
}

/**
 * 回前台同步。
 *
 * 只在 `hidden → visible` 时拉一次：切走时不发请求（用户看不见，取了也没人读，还
 * 会让「关闭后没有后台触达」这句承诺变可疑）。同步走同一个 `load()`，于是它和手动
 * 刷新共用一套作废规则——回前台刚好撞上一次慢请求，旧响应照样落不成。
 *
 * 同步一定会重新请求宿主，不在本地过滤：撤权、项目成员变化、别人刚处理的待决都发生在
 * 宿主侧，本地那份列表只代表「上一次授权下的样子」。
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

// 切走这一屏之后落回的响应没有读者：作废它们，免得旧项目的数据写进已卸载的视图。
onUnmounted(() => {
  document.removeEventListener("visibilitychange", handleVisibilityChange);
  latestList.cancel();
});
</script>

<template>
  <section class="stack">
    <article class="card">
      <h2>待我决定</h2>
      <p class="hint">
        列表来自宿主已持久的事实：覆盖待核实、发送被拦、回执未知、澄清问题、对账案件。
        本屏只受理补证（<span class="mono">observe</span>）——决策入口不派发其它动作码，
        那些动作写明了该去哪个环节。
      </p>
      <p class="hint">
        拉模式：只在打开、点同步、回到本页时取数据，没有轮询也没有推送。
        关闭或切走本页后不会有后台同步与提醒——队列在你回来之前不会自己变新。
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
          <span class="hint">共 {{ total }} 条 · {{ syncedAtLabel }}</span>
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

      <p v-if="targetNotice" class="notice" role="status">{{ targetNotice }}</p>

      <p v-if="syncReport" class="notice" role="status">{{ syncReport }}</p>
      <p v-if="syncNote" class="hint">{{ syncNote }}</p>

      <p v-if="!loading && items.length === 0" class="inactive-note">
        {{ emptyDecisions(committedProject.length > 0) }}
      </p>

      <ul v-else class="decisions">
        <li v-for="entry in viewRows" :key="entry.row.id">
          <button
            type="button"
            class="decision-row"
            :class="{ active: entry.row.id === selectedId }"
            @click="select(entry.item)"
          >
            <span class="badge">{{ entry.row.kind }}</span>
            <span class="mono">{{ entry.row.project }}</span>
            <span class="mono">{{ entry.row.target }}</span>
            <span class="summary">{{ entry.row.summary }}</span>
            <span class="owner">责任人 {{ entry.row.owner }}</span>
            <span class="actions mono">
              {{ entry.row.actions.map((action) => action.code).join(" / ") || "无可采取动作" }}
            </span>
          </button>
        </li>
      </ul>
    </article>

    <article v-if="selected && selectedRow" class="card">
      <h2>决定</h2>
      <p class="hint">
        所需决定：{{ selectedRow.required }} · 当前修订
        <span class="mono">{{ selected.expected_revision || "（该条没有可比对的修订）" }}</span>
      </p>

      <fieldset class="actions-pick">
        <legend>可采取动作</legend>
        <label
          v-for="option in options"
          :key="option.code"
          class="action"
          :class="{ closed: !option.here }"
        >
          <input v-model="form.action" type="radio" :value="option.code" />
          <span>{{ option.label }}</span>
          <small class="mono">{{ option.code }} · {{ option.note }}</small>
        </label>
        <p v-if="options.length === 0" class="hint">{{ noActionNote(selected) }}</p>
      </fieldset>

      <p class="impact">{{ impact }}</p>

      <label>
        备注（人工补证必填）
        <textarea v-model="form.note" rows="2" placeholder="授权范围：验收条款；复验依据：现场核对" />
      </label>
      <div class="grid">
        <label>
          观察时刻
          <input v-model="form.observedAt" type="text" placeholder="2026-12-01T10:00:00Z" />
        </label>
        <label>
          内容摘要（可空）
          <input v-model="form.digest" type="text" placeholder="sha256:…" />
        </label>
        <label>
          版本（可空）
          <input v-model="form.revision" type="text" placeholder="rev-a" />
        </label>
        <label>
          制品修订（可空）
          <input v-model="form.artifactRevision" type="text" placeholder="release-42" />
        </label>
      </div>
      <p class="hint">
        摘要与版本是两件事：摘要是内容，版本是哪个版本。只填摘要不填版本，宿主就判不出
        「同一版本两份摘要」；拿摘要冒充版本会让这条冲突永远报不出来。
      </p>

      <button type="button" :disabled="busy || !canSubmit" @click="submit">
        {{ busy ? "提交中…" : "提交决定" }}
      </button>

      <p v-if="receipt" class="receipt mono">
        {{ describeDecisionReceipt(receipt) }}
      </p>
    </article>

    <p v-else-if="items.length > 0" class="card inactive">
      选一条待决再看决定与影响：本页不在没选中时猜你要决定哪一条。
    </p>

    <p v-if="conflict" class="conflict" role="alert">{{ conflict }}</p>
    <p v-if="notice" class="notice">{{ notice }}</p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
  </section>
</template>

<script setup lang="ts">
/**
 * 屏幕 3.1「交办」。
 *
 * 三段顺序是刻意的：导入 → 草稿 → 提交。草稿挂在跟踪项上，没有宿主引用就没有
 * 草稿；提交挂在一份已保存的草稿上，没有修订号就没有可审的版本。界面用禁用状态
 * 表达这条链，而不是让人点了再被 422 拒绝。
 *
 * 业务判断全部在 `screen31.ts`，这里只做状态与画法。
 */
import { computed, reactive, ref, watch } from "vue";

import { describeError, newIdempotencyKey } from "../api.js";
import type { HostClient } from "../api.js";
import {
  ASSIGNMENT_KINDS,
  buildAssignment,
  buildDraft,
  buildObservation,
  buildSend,
  describeAssignment,
  describeDraft,
  describeImpactPreview,
  impactPreviewPath,
  describeObservation,
  describeSend,
  toTargets,
} from "../screen31.js";
import type { AssignmentForm, DraftForm, ObservationForm, TargetInput } from "../screen31.js";
import type {
  DeliveryObservationResponse,
  DraftResponse,
  ImpactPreviewView,
  DraftSendResponse,
  WorkbenchAssignmentResponse,
} from "../generated/api.js";

const props = defineProps<{
  client: HostClient;
  /** 链接带来的项目。只在挂载时读一次：换项目由 `App.vue` 整块重建本屏。 */
  initialProject?: string;
}>();

const form = reactive({
  kind: "import-artifact",
  // 交办页的项目是表单字段，不是过滤条件：链接给的值只做初值，用户随时可改。
  projectId: props.initialProject?.trim() ?? "",
  acceptance: "",
  targets: [{ customerId: "", environment: "", deploymentUnit: "" }] as TargetInput[],
  connectionId: "",
  objectType: "pull-request",
  objectId: "",
  url: "",
  gitPath: "",
  gitRef: "",
});

const draft = reactive<DraftForm>({
  purpose: "fixed-notice",
  text: "",
  gaps: "",
  recipients: "",
});

/** 补证只收「依据」：跟踪项来自刚导入的回执，目标来自上面填的那几行。 */
const observation = reactive<ObservationForm>({ trackingId: "", note: "" });
const observeTarget = ref(0);

const targetChannel = ref("");
const busy = ref(false);
const error = ref("");
const notice = ref("");

const assignment = ref<WorkbenchAssignmentResponse | null>(null);
const savedDraft = ref<DraftResponse | null>(null);
const receipt = ref<DraftSendResponse | null>(null);
const observed = ref<DeliveryObservationResponse | null>(null);

const impactRevision = ref("");
const impactCompareTo = ref("");
const impactPreview = ref<ImpactPreviewView | null>(null);
const impactError = ref("");
const impactBusy = ref(false);
const impactLines = computed(() =>
  impactPreview.value ? describeImpactPreview(impactPreview.value) : [],
);

/** 幂等键由界面持有：失败重试要落回同一次，改表单才换新键。 */
const assignKey = ref("");
const obsKey = ref("");
const sendKey = ref("");
const chosenTarget = ref(0);

watch(form, () => {
  assignKey.value = "";
}, { deep: true });

watch(observation, () => {
  obsKey.value = "";
}, { deep: true });

const kindNote = computed(
  () => ASSIGNMENT_KINDS.find((item) => item.value === form.kind)?.note ?? "",
);

const targetRows = computed(() => toTargets(form.targets));

function addTarget() {
  form.targets.push({ customerId: "", environment: "", deploymentUnit: "" });
}

function removeTarget(index: number) {
  if (form.targets.length <= 1) {
    return;
  }
  form.targets.splice(index, 1);
  chosenTarget.value = Math.min(chosenTarget.value, form.targets.length - 1);
}

async function run(task: () => Promise<void>) {
  busy.value = true;
  error.value = "";
  notice.value = "";
  try {
    await task();
  } catch (err) {
    // 宿主的 `reason` 只用于展示；代码路径按 `ApiError.code` 分流（见 api.ts）。
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

async function loadImpactPreview() {
  const projectId = form.projectId.trim();
  const revision = impactRevision.value.trim();
  impactError.value = "";
  if (!projectId || !revision) {
    impactError.value = "影响预览需要项目标识与工作包修订";
    return;
  }
  impactBusy.value = true;
  try {
    impactPreview.value = await props.client.get<ImpactPreviewView>(
      impactPreviewPath(projectId, revision, impactCompareTo.value),
    );
  } catch (err) {
    impactPreview.value = null;
    impactError.value = describeError(err);
  } finally {
    impactBusy.value = false;
  }
}

async function submitAssignment() {
  if (assignKey.value === "") {
    assignKey.value = newIdempotencyKey("assign");
  }
  const built = buildAssignment(form as AssignmentForm, new Date().toISOString(), assignKey.value);
  if (!built.ok) {
    error.value = built.error;
    return;
  }
  await run(async () => {
    const response = await props.client.post<WorkbenchAssignmentResponse>(
      "/api/v1/workbench/assignments",
      built.value,
    );
    assignment.value = response;
    savedDraft.value = null;
    receipt.value = null;
    observed.value = null;
    // 刚导入的跟踪项就是补证的对象：让人再手打一遍 ID 只会多一个抄错的地方。
    observation.trackingId = response.tracking_id;
    // 成功即消费掉这个键：再点一次是「又一次导入」，不是「重试」。
    assignKey.value = "";
    notice.value = describeAssignment(response);
  });
}

/**
 * 登记一条人工补证。
 *
 * 这是「保存草稿」的前置：草稿要引用一个证据修订，而目标上没有观察就没有证据修订，
 * 保存会回 `DRAFT_NO_EVIDENCE`。补证不产生出站，也不改任何人的结论——它只是把
 * 「我核对过什么」写进库里，判定仍由宿主按同一套规则重算。
 */
async function recordObservation() {
  if (!assignment.value) {
    return;
  }
  const rows = targetRows.value;
  if (!rows.ok) {
    error.value = rows.error;
    return;
  }
  const target = rows.value[observeTarget.value] ?? rows.value[0];
  if (!target) {
    error.value = "请选择一个客户目标";
    return;
  }
  if (obsKey.value === "") {
    obsKey.value = newIdempotencyKey("observe");
  }
  const built = buildObservation(
    observation,
    target,
    new Date().toISOString(),
    obsKey.value,
  );
  if (!built.ok) {
    error.value = built.error;
    return;
  }
  await run(async () => {
    const response = await props.client.post<DeliveryObservationResponse>(
      "/api/v1/delivery-observations",
      built.value,
    );
    observed.value = response;
    savedDraft.value = null;
    receipt.value = null;
    obsKey.value = "";
    notice.value = describeObservation(response);
  });
}

async function saveDraft() {
  if (!assignment.value) {
    return;
  }
  const rows = targetRows.value;
  if (!rows.ok) {
    error.value = rows.error;
    return;
  }
  const target = rows.value[chosenTarget.value] ?? rows.value[0];
  if (!target) {
    error.value = "请选择一个客户目标";
    return;
  }
  const built = buildDraft(draft, target);
  if (!built.ok) {
    error.value = built.error;
    return;
  }
  const trackingId = assignment.value.tracking_id;
  await run(async () => {
    const response = await props.client.post<DraftResponse>(
      `/api/v1/feedback-receipts/${encodeURIComponent(trackingId)}/drafts`,
      built.value,
    );
    savedDraft.value = response;
    receipt.value = null;
    notice.value = describeDraft(response);
  });
}

async function submitDraft() {
  if (!assignment.value || !savedDraft.value) {
    return;
  }
  if (sendKey.value === "") {
    sendKey.value = newIdempotencyKey("send");
  }
  const built = buildSend(savedDraft.value, targetChannel.value, sendKey.value);
  if (!built.ok) {
    error.value = built.error;
    return;
  }
  const trackingId = assignment.value.tracking_id;
  const draftId = savedDraft.value.draft_id;
  await run(async () => {
    const response = await props.client.post<DraftSendResponse>(
      `/api/v1/feedback-receipts/${encodeURIComponent(trackingId)}/drafts/${encodeURIComponent(draftId)}/send`,
      built.value,
    );
    receipt.value = response;
    sendKey.value = "";
    notice.value = describeSend(response);
  });
}
</script>

<template>
  <section class="stack">
    <article class="card">
      <h2>1 · 导入已有成果</h2>
      <p class="hint">
        本切片只接受已有成果导入。需求、问题单、设计材料、测试材料与场景包在这里只显示、
        不可提交——宿主会把它们以稳定原因拒绝，界面提前说明。
      </p>

      <fieldset class="kinds">
        <legend>交办类型</legend>
        <label
          v-for="kind in ASSIGNMENT_KINDS"
          :key="kind.value"
          class="kind"
          :class="{ closed: !kind.open }"
        >
          <input v-model="form.kind" type="radio" :value="kind.value" :disabled="!kind.open" />
          <span>{{ kind.label }}</span>
          <small>{{ kind.note }}</small>
        </label>
      </fieldset>
      <p class="hint">{{ kindNote }}</p>

      <div class="grid">
        <label>
          项目标识
          <input v-model="form.projectId" type="text" placeholder="project-1" />
        </label>
        <label>
          验收 / 需求
          <input v-model="form.acceptance" type="text" placeholder="登录偶发 500" />
        </label>
      </div>

      <fieldset class="targets">
        <legend>客户目标</legend>
        <div v-for="(row, index) in form.targets" :key="index" class="target-row">
          <input v-model="row.customerId" type="text" placeholder="客户 ID（acme）" />
          <input v-model="row.environment" type="text" placeholder="环境（prod）" />
          <input v-model="row.deploymentUnit" type="text" placeholder="部署单元（可空）" />
          <button type="button" class="ghost" :disabled="form.targets.length <= 1" @click="removeTarget(index)">
            移除
          </button>
        </div>
        <button type="button" class="ghost" @click="addTarget">再加一个目标</button>
      </fieldset>

      <fieldset v-if="form.kind === 'import-artifact'" class="source">
        <legend>来源（已有制品）</legend>
        <div class="grid">
          <label>
            连接标识
            <input v-model="form.connectionId" type="text" placeholder="gh-1" />
          </label>
          <label>
            对象类型
            <input v-model="form.objectType" type="text" placeholder="pull-request" />
          </label>
          <label>
            对象标识
            <input v-model="form.objectId" type="text" placeholder="PR_kw318" />
          </label>
          <label>
            链接（可空）
            <input v-model="form.url" type="text" placeholder="acme/web#318" />
          </label>
        </div>
        <p class="hint">观察时刻由本页在提交时取当下，不从输入框来。</p>
      </fieldset>

      <fieldset v-else class="source">
        <legend>来源（Git 提交）</legend>
        <div class="grid">
          <label>
            连接标识
            <input v-model="form.connectionId" type="text" placeholder="gh-1" />
          </label>
          <label>
            本地仓库路径
            <input v-model="form.gitPath" type="text" placeholder="E:\\work\\repo" />
          </label>
          <label>
            提交或引用
            <input v-model="form.gitRef" type="text" placeholder="HEAD" />
          </label>
        </div>
        <p class="hint">路径由宿主读取；界面不传字节，也不复制仓库。</p>
      </fieldset>

      <button type="button" :disabled="busy" @click="submitAssignment">
        {{ busy ? "提交中…" : "导入" }}
      </button>

      <p v-if="assignment" id="assignment-receipt" class="receipt mono">
        宿主引用 {{ assignment.tracking_id }} · 修订 {{ assignment.version }} ·
        {{ assignment.created ? "新建" : "同键重放" }}
      </p>
    </article>

    <article class="card">
      <h2>影响预览（只读）</h2>
      <p class="hint">
        预览只回答「哪些交付目标可能与这次工作包修订有关」。没有依赖边或目标关联时，
        未知项会原样列出；界面不会把候选为空写成「没有影响」。
      </p>
      <div class="grid">
        <label>
          工作包修订
          <input v-model="impactRevision" type="text" placeholder="wp-rev-1" />
        </label>
        <label>
          对比旧修订（可空）
          <input v-model="impactCompareTo" type="text" placeholder="wp-rev-0" />
        </label>
      </div>
      <button type="button" :disabled="impactBusy" @click="loadImpactPreview">
        {{ impactBusy ? "读取中…" : "读取影响预览" }}
      </button>
      <p v-if="impactError" class="error" role="alert">{{ impactError }}</p>
      <ul v-if="impactLines.length > 0" class="reconciliation">
        <li v-for="(line, index) in impactLines" :key="index">{{ line }}</li>
      </ul>
    </article>

    <article class="card" :class="{ inactive: !assignment }">
      <h2>2 · 登记补证</h2>
      <p class="hint">
        草稿要引用一个证据修订；目标上还没有任何观察时，保存草稿会被宿主拒（DRAFT_NO_EVIDENCE）。
        人工补证记录「负责人自己核对过什么」：它不来自连接器，也不产生出站，判定仍由宿主按同一套规则重算。
      </p>

      <div class="grid">
        <label>
          落在哪个目标
          <select v-model.number="observeTarget" :disabled="!assignment">
            <option v-for="(row, index) in form.targets" :key="index" :value="index">
              {{ row.customerId || "未填客户" }} · {{ row.environment || "未填环境" }}
            </option>
          </select>
        </label>
      </div>
      <label>
        核对依据
        <textarea v-model="observation.note" rows="2" placeholder="核对依据（写给之后复查的人）" />
      </label>
      <button type="button" :disabled="busy || !assignment" @click="recordObservation">
        登记补证
      </button>
      <p v-if="observed" class="receipt mono">{{ describeObservation(observed) }}</p>
    </article>

    <article class="card" :class="{ inactive: !assignment }">
      <h2>3 · 答复草稿</h2>
      <p class="hint">
        草稿挂在刚导入的跟踪项上。保存草稿不产生任何出站：发送意图与 outbox 都不动。
        草稿也不会被自动批准或自动发出——要发就得在这里按下方的「提交」，
        而提交只登记意图，送达由宿主对账。
      </p>

      <div class="grid">
        <label>
          答复用途
          <input v-model="draft.purpose" type="text" placeholder="fixed-notice" />
        </label>
        <label>
          落在哪个目标
          <select v-model.number="chosenTarget" :disabled="!assignment">
            <option v-for="(row, index) in form.targets" :key="index" :value="index">
              {{ row.customerId || "未填客户" }} · {{ row.environment || "未填环境" }}
            </option>
          </select>
        </label>
      </div>

      <label>
        正文
        <textarea v-model="draft.text" rows="4" placeholder="已按约定修复，请复核。" />
      </label>
      <div class="grid">
        <label>
          已知缺口（每行一条）
          <textarea v-model="draft.gaps" rows="2" placeholder="旧版本客户端未覆盖" />
        </label>
        <label>
          收件人（逗号分隔，留空用目标客户）
          <textarea v-model="draft.recipients" rows="2" placeholder="ops@example.com" />
        </label>
      </div>

      <button type="button" :disabled="busy || !assignment" @click="saveDraft">
        保存草稿
      </button>
      <p v-if="savedDraft" class="receipt mono">
        草稿 {{ savedDraft.draft_id }} · 修订 {{ savedDraft.revision }} · 状态
        {{ savedDraft.status }} · 未提交（不会自动批准，也不会自动发出）
      </p>
    </article>

    <article class="card" :class="{ inactive: !savedDraft }">
      <h2>4 · 提交</h2>
      <p class="hint">
        提交拿已保存的那一版去受理：回传文本修订与证据修订，带上界面持有的幂等键。
        受理只登记意图，送达状态由宿主对账，不在这里重发。
      </p>
      <label>
        目标通道
        <input v-model="targetChannel" type="text" placeholder="channel-local" />
      </label>
      <button type="button" :disabled="busy || !savedDraft" @click="submitDraft">
        提交
      </button>
      <p v-if="receipt" class="receipt mono">
        意图 {{ receipt.send_intent_id }} · 送达 {{ receipt.delivery_status }} ·
        修订 {{ receipt.text_revision }}{{ receipt.replayed ? " · 同键重放" : "" }}
      </p>
    </article>

    <p v-if="notice" class="notice">{{ notice }}</p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
  </section>
</template>

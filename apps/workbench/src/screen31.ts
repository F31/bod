/**
 * 屏幕 3.1「交办」的纯逻辑：类型闸门、请求体装配、回执文案。
 *
 * 放在组件外面有三个理由：
 * 1. 闸门名单必须与宿主一致（`workbench_ia::assignment_write_open`）——写成数据而不是
 *    散在模板里的 `v-if`，两边对照时看得见。
 * 2. 请求体是契约生成的类型，字段写错要在编译期红，而不是等宿主 422。
 * 3. 不依赖 Vue，`node --test` 能直接覆盖这些判断。
 */

import type {
  DeliveryObservationRequest,
  DeliveryObservationResponse,
  DraftCreateRequest,
  DraftResponse,
  DraftSendRequest,
  DraftSendResponse,
  SourceRef,
  TargetRef,
  WorkbenchAssignmentRequest,
  ImpactPreviewView,
  WorkbenchAssignmentResponse,
} from "./generated/api.js";
import type { Built } from "./result.js";

/** 本切片允许写入的交办类型。 */
export type OpenKind = "import-artifact" | "import-git";

export interface KindOption {
  readonly value: string;
  readonly label: string;
  readonly open: boolean;
  readonly note: string;
}

/**
 * 与 `workbench_ia::assignment_write_open` 同一份名单。
 *
 * 未开放的类型留在列表里而不是隐藏：用户需要知道有这一类、以及为什么现在不能用。
 * 隐藏会让人以为是缺功能，写清楚才会得到「等切片」的正确预期。
 */
export const ASSIGNMENT_KINDS: readonly KindOption[] = [
  {
    value: "import-artifact",
    label: "导入已有制品",
    open: true,
    note: "引用已在别处存在的交付物；宿主只登记，不复制内容",
  },
  {
    value: "import-git",
    label: "导入 Git 提交",
    open: true,
    note: "宿主读取已登记的本地仓库，回执带对象与摘要",
  },
  { value: "requirement", label: "需求", open: false, note: "本切片未开放" },
  { value: "issue", label: "问题单", open: false, note: "本切片未开放" },
  { value: "design", label: "设计材料", open: false, note: "本切片未开放" },
  { value: "test", label: "测试材料", open: false, note: "本切片未开放" },
  {
    value: "scene-pack",
    label: "场景包",
    open: false,
    note: "本切片只展示标识与版本；启用另立切片",
  },
];

const OPEN_KINDS: readonly OpenKind[] = ["import-artifact", "import-git"];

export function isOpenKind(value: string): value is OpenKind {
  return (OPEN_KINDS as readonly string[]).includes(value);
}

/** 目标行的界面模型；空串表示未填，不在组件里用 `undefined` 区分三态。 */
export interface TargetInput {
  customerId: string;
  environment: string;
  deploymentUnit: string;
}

export interface AssignmentForm {
  kind: string;
  projectId: string;
  acceptance: string;
  targets: readonly TargetInput[];
  connectionId: string;
  objectType: string;
  objectId: string;
  url: string;
  gitPath: string;
  gitRef: string;
}

export interface DraftForm {
  purpose: string;
  text: string;
  gaps: string;
  recipients: string;
}

/** 补证表单。只收「哪条跟踪项」与「核对依据」——目标由调用方从已填的行里选。 */
export interface ObservationForm {
  trackingId: string;
  note: string;
}

/** 装配结果：要么给出可以直接发的请求体，要么给一句人能照着改的原因。 */
export type { Built };

function splitList(text: string): string[] {
  return text
    .split(/[,，\n]/)
    .map((value) => value.trim())
    .filter((value) => value.length > 0);
}

function splitLines(text: string): string[] {
  return text
    .split(/\r?\n/)
    .map((value) => value.trim())
    .filter((value) => value.length > 0);
}

/** 目标行 → 契约的 `TargetRef`；缺客户或缺环境就指出是第几行。 */
export function toTargets(rows: readonly TargetInput[]): Built<TargetRef[]> {
  const targets: TargetRef[] = [];
  for (const [index, row] of rows.entries()) {
    const customerId = row.customerId.trim();
    const environment = row.environment.trim();
    if (!customerId || !environment) {
      return { ok: false, error: `目标 ${index + 1} 需要同时填客户与环境` };
    }
    const unit = row.deploymentUnit.trim();
    targets.push({
      customer_id: customerId,
      environment,
      // 契约里这一项可空；空串会被宿主当成「一个叫空串的部署单元」，所以显式 null。
      deployment_unit: unit.length > 0 ? unit : null,
    });
  }
  if (targets.length === 0) {
    return { ok: false, error: "至少要有一个客户目标" };
  }
  return { ok: true, value: targets };
}

/**
 * 交办请求体。
 *
 * `observedAt` 由调用方给：界面上「我什么时候看到的」与「宿主什么时候收到的」是两件事，
 * 混成一个会让导入的观察时刻随重试漂移。
 */
export function buildAssignment(
  form: AssignmentForm,
  observedAt: string,
  idempotencyKey: string,
): Built<WorkbenchAssignmentRequest> {
  if (!isOpenKind(form.kind)) {
    return { ok: false, error: "本切片只接受已有成果导入" };
  }
  const kind = form.kind;
  const projectId = form.projectId.trim();
  if (!projectId) {
    return { ok: false, error: "项目标识不能为空" };
  }
  const key = idempotencyKey.trim();
  if (!key) {
    // 没有键时宿主会按内容指纹兜底，但导入的「重试」语义应当由界面持有，
    // 否则两次点击之间的时间差会造出两条跟踪项。
    return { ok: false, error: "缺少幂等键：没有它重试会变成第二次导入" };
  }
  const targets = toTargets(form.targets);
  if (!targets.ok) {
    return targets;
  }
  const acceptance = form.acceptance.trim();

  if (kind === "import-artifact") {
    const source = buildSource(form, observedAt);
    if (!source.ok) {
      return source;
    }
    return {
      ok: true,
      value: {
        kind,
        project_id: projectId,
        idempotency_key: key,
        acceptance,
        targets: targets.value,
        source: source.value,
      },
    };
  }

  const connectionId = form.connectionId.trim();
  const path = form.gitPath.trim();
  const gitRef = form.gitRef.trim();
  if (!connectionId) {
    return { ok: false, error: "Git 导入需要连接标识" };
  }
  if (!path) {
    return { ok: false, error: "Git 导入需要本地仓库路径" };
  }
  if (!gitRef) {
    return { ok: false, error: "Git 导入需要提交或引用" };
  }
  return {
    ok: true,
    value: {
      kind,
      project_id: projectId,
      idempotency_key: key,
      acceptance,
      targets: targets.value,
      connection_id: connectionId,
      path,
      git_ref: gitRef,
    },
  };
}

function buildSource(form: AssignmentForm, observedAt: string): Built<SourceRef> {
  const connectionId = form.connectionId.trim();
  const objectType = form.objectType.trim();
  const objectId = form.objectId.trim();
  if (!connectionId) {
    return { ok: false, error: "来源需要连接标识" };
  }
  if (!objectType) {
    return { ok: false, error: "来源需要对象类型（如 pull-request）" };
  }
  if (!objectId) {
    return { ok: false, error: "来源需要对象标识" };
  }
  const url = form.url.trim();
  return {
    ok: true,
    value: {
      connection_id: connectionId,
      object_type: objectType,
      object_id: objectId,
      url: url.length > 0 ? url : null,
      observed_at: observedAt,
    },
  };
}

/**
 * 人工补证的请求体。
 *
 * 为什么是 `manual-evidence` 而不是 `deployment`：连接器观察缺省拿 `source.digest`
 * 当来源修订去查 `delivery_source_revisions`，而 HTTP 导入目前不写那一行（报告 §五），
 * 于是「导入完紧跟一条连接器观察」必回 `SOURCE_REVISION_NOT_FOUND`。
 * 人工补证不挂来源修订——它的依据写在 `note` 里，这是唯一不需要额外前置事实的入口。
 *
 * 也因此 `note` 必须非空：没有依据的「我核对过了」不是证据，宿主会拒，
 * 这里先拒能把话说清楚。
 */
export function buildObservation(
  form: ObservationForm,
  target: TargetRef,
  observedAt: string,
  idempotencyKey: string,
): Built<DeliveryObservationRequest> {
  const trackingId = form.trackingId.trim();
  if (!trackingId) {
    return { ok: false, error: "补证需要先导入一条成果：没有跟踪项就没有可补证的对象" };
  }
  const note = form.note.trim();
  if (!note) {
    return {
      ok: false,
      error: "补证需要写清核对依据：没有依据的「我确认过」不能当证据（宿主也会拒）",
    };
  }
  const key = idempotencyKey.trim();
  if (!key) {
    return { ok: false, error: "缺少幂等键：没有它重试会变成第二条观察" };
  }
  if (!observedAt.trim()) {
    return { ok: false, error: "缺少观察时刻" };
  }
  return {
    ok: true,
    value: {
      tracking_id: trackingId,
      // 直指跟踪项时项目归属由宿主按跟踪项取，界面上没有第二个真值可写。
      targets: [target],
      // 空连接标识是如实的：人工补证不来自任何一个连接器实例。
      source: {
        connection_id: "",
        // 来源对象类型写 `manual`：这条观察由人录入，不是抓来的上游对象。
        object_type: "manual",
        observed_at: observedAt,
      },
      // 界面没有「来源内序号」这个概念：乱序重排是连接器路径的事。
      source_sequence: 1,
      kind: "manual-evidence",
      source_kind: "manual",
      // 不主张「同一版本」：留空是如实表达，不是猜一个。
      revision: "",
      note,
      idempotency_key: key,
    },
  };
}

/**
 * 草稿请求体。保存**不产生出站**，所以这里没有幂等键要求：
 * 宿主按内容指纹兜底，同内容重复保存落回同一份草稿。
 */
export function buildDraft(form: DraftForm, target: TargetRef): Built<DraftCreateRequest> {
  const purpose = form.purpose.trim();
  if (!purpose) {
    return { ok: false, error: "答复用途不能为空（如 fixed-notice）" };
  }
  const text = form.text.trim();
  if (!text) {
    return { ok: false, error: "草稿正文不能为空" };
  }
  const recipients = splitList(form.recipients);
  const request: DraftCreateRequest = {
    target,
    purpose,
    text,
    gaps: splitLines(form.gaps),
    references: [],
    // 证据修订由宿主派生，调用方写什么都不改变结果；留空是如实表达「我不知道」。
    evidence_revision: "",
    // 收件人留空表示「用目标客户」：显式空数组是另一种语义（不通知任何人），
    // 那不可审，宿主会以 DRAFT_RECIPIENT_REQUIRED 拒绝。这里不替人做这个决定。
    ...(recipients.length > 0 ? { recipients } : {}),
  };
  return { ok: true, value: request };
}

/** 提交请求体：回传已审的文本修订与证据修订，带上界面持有的幂等键。 */
export function buildSend(
  draft: DraftResponse,
  targetChannel: string,
  idempotencyKey: string,
): Built<DraftSendRequest> {
  const channel = targetChannel.trim();
  if (!channel) {
    return { ok: false, error: "目标通道不能为空" };
  }
  const key = idempotencyKey.trim();
  if (!key) {
    return { ok: false, error: "缺少幂等键：没有它重试会变成第二次外发" };
  }
  return {
    ok: true,
    value: {
      text_revision: draft.revision,
      evidence_revision: draft.evidence_revision,
      target_channel: channel,
      idempotency_key: key,
    },
  };
}

/** 导入回执：宿主引用与修订是屏幕上必须能对上的两个数。 */
export function describeAssignment(response: WorkbenchAssignmentResponse): string {
  const head = response.created ? "已导入" : "已存在（同一幂等键）";
  const git = response.git
    ? ` · 提交 ${response.git.object_id} · 摘要 ${response.git.content_sha256}`
    : "";
  return `${head} · 宿主引用 ${response.tracking_id} · 修订 ${response.version}${git}`;
}

/** 补证回执：写清「记到了哪个目标上」与「会不会改判定」，不替人宣布结论。 */
export function describeObservation(response: DeliveryObservationResponse): string {
  const replay = response.replayed ? " · 同键重放" : "";
  return `补证 ${response.observation_id} · 目标 ${response.target_id} · 跟踪项修订 ${response.version} · 结论${
    response.applied ? "已按新证据重算" : "未变（证据不足以改判）"
  }${replay}`;
}

/** 草稿回执：明确写「未提交」，避免把「已保存」读成「已发出」。 */
export function describeDraft(response: DraftResponse): string {
  return `草稿 ${response.draft_id} · 修订 ${response.revision} · 状态 ${response.status} · 未提交（不产生出站）`;
}

/** 提交回执：意图 ID 是之后对账的唯一把手，不在这里重发。 */
export function describeSend(response: DraftSendResponse): string {
  const replay = response.replayed ? " · 同一幂等键重放" : "";
  return `已受理 · 意图 ${response.send_intent_id} · 送达状态 ${response.delivery_status}${replay}`;
}


/** 影响预览的只读路径；项目与修订都做 URL 编码，不让分隔符伪造参数。 */
export function impactPreviewPath(
  projectId: string,
  workPackageRevision: string,
  compareTo = "",
): string {
  const base = `/api/v1/workbench/impact-previews?project_id=${encodeURIComponent(projectId)}&work_package_revision=${encodeURIComponent(workPackageRevision)}`;
  return compareTo.trim() === ""
    ? base
    : `${base}&compare_to=${encodeURIComponent(compareTo.trim())}`;
}

/** 预览文案：候选目标可为空；未知项必须原样显示，不写成「没有影响」。 */
export function describeImpactPreview(view: ImpactPreviewView): string[] {
  const lines: string[] = [];
  if (view.affected_targets.length === 0) {
    lines.push("候选影响目标：没有列出任何目标；这不等于没有影响。");
  } else {
    lines.push(`候选影响目标（${view.affected_targets.length}）：`);
    for (const item of view.affected_targets) {
      const unit = item.target.deployment_unit || "整个环境";
      lines.push(
        `${item.tracking_id} · ${item.target.customer_id}/${item.target.environment}/${unit} · ${item.status}`,
      );
    }
  }
  if (view.revision_diff) {
    lines.push(
      `新旧修订：${view.revision_diff.compare_to}（spec ${view.revision_diff.spec_revision ?? "未知"}，acceptance ${view.revision_diff.acceptance_revision ?? "未知"}；${view.revision_diff.note}）`,
    );
  }
  lines.push(`成本依据：${view.cost_basis}`);
  for (const unknown of view.unknowns) {
    lines.push(`未知：${unknown}`);
  }
  lines.push("新旧内容差异：本切片没有差异事实源，界面不显示差异结论。");
  return lines;
}

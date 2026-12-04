/**
 * 屏幕 3.2「待我决定」的纯逻辑：动作闸门、影响文案、提交体装配、回执文案。
 *
 * 与屏幕 3.1 的分工不变：组件只管状态与画法，判断都留在这里，`node --test` 能直接覆盖。
 *
 * 这一屏有一条必须写在最前面的现实：宿主决策入口 `POST /workbench/decisions/{id}`
 * **只派发 `observe`**。其余动作码（`draft` / `send` / `link-source`）虽然出现在
 * `available_actions` 里、也各有自己的已实现路由，但从这个入口提交会得到
 * 422 `DECISION_ACTION_UNSUPPORTED`。所以界面不能把它们渲染成可点的「提交」，
 * 而要写明去哪个环节做——把宿主的缺口摊开，而不是让点下去变成一次失败。
 */

import { ApiError } from "./api.js";
import { isResend, readDisposition } from "./disposition.js";
import type { Built } from "./result.js";
import type {
  DecisionItem,
  WorkbenchDecisionRequest,
  WorkbenchDecisionResponse,
} from "./generated/api.js";

/** 一个动作码在本屏的可提交性。`here=false` 的动作仍然展示，只是标明去别处做。 */
export interface ActionOption {
  readonly code: string;
  readonly label: string;
  readonly here: boolean;
  readonly note: string;
}

/**
 * 动作码 → 界面语义。
 *
 * 名单取自宿主 `delivery_api::ACTION_*`：这四个是投影有可能列出的码。
 * `correct` 不在决策动作表里，所以不列——列了就等于承诺一个宿主不会受理的码。
 */
const ACTION_OPTIONS: readonly ActionOption[] = [
  {
    code: "observe",
    label: "补证观察",
    here: true,
    note: "以人工证据记一条观察，按新证据重算该目标的覆盖结论",
  },
  {
    code: "draft",
    label: "重装草稿",
    here: false,
    note: "在交办页对同一跟踪项保存草稿；决策入口不派发 draft",
  },
  {
    code: "send",
    label: "重新提交",
    here: false,
    note: "在交办页提交草稿；发送需发布操作人资格，决策入口不派发 send",
  },
  {
    code: "link-source",
    label: "关联来源",
    here: false,
    note: "在交办页导入已有成果；决策入口不派发 link-source",
  },
];

/** 未知码不当作「可提交」：宿主没登记的动作码只会被拒。 */
export function describeAction(code: string): ActionOption {
  return (
    ACTION_OPTIONS.find((option) => option.code === code) ?? {
      code,
      label: code,
      here: false,
      note: "宿主未在本切片开放该动作码",
    }
  );
}

/** 某一条待决的动作，按宿主给的顺序展开（顺序是投影决定的，界面不改写）。 */
export function actionOptions(item: DecisionItem): ActionOption[] {
  return item.available_actions.map(describeAction);
}

/** 本屏能提交的动作。为空表示这一条只能看、不能在这里动。 */
export function submittableActions(item: DecisionItem): ActionOption[] {
  return actionOptions(item).filter((option) => option.here);
}

const KIND_LABELS: Record<string, string> = {
  coverage: "覆盖待核实",
  "send-blocked": "发送被拦",
  "send-unknown": "回执未知",
  question: "待澄清",
  case: "对账案件",
};

export function kindLabel(kind: string): string {
  return KIND_LABELS[kind] ?? kind;
}

/** 责任人：宿主用 `unassigned` 这个哨兵表示没有负责人，直接显示会像一个人名。 */
export function ownerLabel(blockingActor: string): string {
  const trimmed = blockingActor.trim();
  return trimmed === "" || trimmed === "unassigned" ? "未指派" : trimmed;
}

export interface DecisionRow {
  readonly id: string;
  readonly kind: string;
  readonly project: string;
  readonly target: string;
  readonly summary: string;
  readonly owner: string;
  readonly required: string;
  readonly actions: readonly ActionOption[];
}

/**
 * 列表行：项目 / 目标 / 阻塞 / 责任人 / 所需决定 / 可采取动作。
 *
 * 目标是「客户/环境」两段；没有目标的条目（发送意图、对账案件、澄清问题）
 * 退回用 `subject`——那是宿主给的标识，比编一个空目标诚实。
 */
export function decisionRow(item: DecisionItem): DecisionRow {
  const customer = (item.customer_id ?? "").trim();
  const environment = (item.environment ?? "").trim();
  const target = customer && environment ? `${customer}/${environment}` : item.subject;
  return {
    id: item.id,
    kind: kindLabel(item.kind),
    project: item.project_id,
    target,
    summary: item.summary,
    owner: ownerLabel(item.blocking_actor),
    required: item.required_decision,
    actions: actionOptions(item),
  };
}

/** 提交前的表单。空串表示「不填」，不在这里用 `undefined` 造第三种状态。 */
export interface DecisionForm {
  action: string;
  note: string;
  observedAt: string;
  digest: string;
  revision: string;
  artifactRevision: string;
}

/**
 * 观察时刻的形态校验。
 *
 * 宿主 `parse_observed_at` 要求 RFC 3339 且时区必须是 `Z` 或 `±HH:MM`（`+0800` 会被拒），
 * 这里先挡一次是为了把「格式不对」指出来。合法性（2 月 30 日之类）仍由宿主判——
 * 界面不重写日历。
 */
const OBSERVED_AT = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$/;

export function isObservedAt(text: string): boolean {
  return OBSERVED_AT.test(text.trim());
}

/**
 * 决定提交体。
 *
 * 逐条挡在宿主前面，但理由都指向宿主的真实拒绝码，不自己发明规则：
 * 动作不在本条目候选里、非 observe、修订为空、备注为空（人工补证必须有）、时刻不合形。
 */
export function buildDecisionSubmission(
  item: DecisionItem,
  form: DecisionForm,
  idempotencyKey: string,
): Built<WorkbenchDecisionRequest> {
  const action = form.action.trim();
  if (!item.available_actions.includes(action)) {
    return {
      ok: false,
      error: `「${action}」不在该条待决的可采取动作里（宿主会回 422 DECISION_ACTION_NOT_ALLOWED）`,
    };
  }
  // 对账条目即使被列了 `send` 也不许从这个入口发出去：结果未明时重发就是第二次外发。
  // 界面把按钮藏掉是呈现，这里才是闸门——两者的判据是同一个处置值。
  if (isResend(action) && readDisposition(item.disposition) === "reconcile") {
    return {
      ok: false,
      error:
        "结果未明时不得直接重发：先按条目标识查证，或提交具名证据；重发会变成第二次外发",
    };
  }
  const option = describeAction(action);
  if (!option.here) {
    return {
      ok: false,
      error: `本屏不代提交「${option.label}」：${option.note}`,
    };
  }
  const expected = item.expected_revision.trim();
  if (!expected) {
    // 澄清问题与对账案件没有可比对的修订，宿主给的就是空串；这类条目在
    // `available_actions` 里本来也没有动作。所以这不是安全闸门，而是把
    // 「这一条不在这里提交」提前说清楚，别让人填完一屏再吃一次 422。
    return {
      ok: false,
      error: "该条待决没有可比对的修订（宿主侧也没有可提交的动作）：先按「所需决定」处理",
    };
  }
  const key = idempotencyKey.trim();
  if (!key) {
    return { ok: false, error: "缺少幂等键：没有它重试会变成第二次决定" };
  }
  const note = form.note.trim();
  if (!note) {
    return { ok: false, error: "人工补证必须写备注：宿主以 EmptyManualEvidenceNote 拒绝空备注" };
  }
  const observedAt = form.observedAt.trim();
  if (!observedAt) {
    return { ok: false, error: "观察时刻不能为空：它决定「什么时候看到的」，不是宿主收文的时刻" };
  }
  if (!isObservedAt(observedAt)) {
    return { ok: false, error: "观察时刻要写成 2026-12-01T10:00:00Z 或 2026-12-01T18:00:00+08:00" };
  }
  const digest = form.digest.trim();
  const revision = form.revision.trim();
  const artifactRevision = form.artifactRevision.trim();
  return {
    ok: true,
    value: {
      action,
      expected_revision: expected,
      idempotency_key: key,
      note,
      observed_at: observedAt,
      // 契约里摘要与制品修订是 `string | null`：空串会被当成「摘要就是空串」，
      // 而宿主把它当「没有摘要」处理——显式 null 让两边的意思对齐。
      digest: digest.length > 0 ? digest : null,
      // `revision` 相反：契约给了 `default: ""`，空串正是「调用方不声称版本」。
      // 拿摘要冒充版本会让「同版本两份摘要」这条冲突永远报不出来（见宿主注释）。
      revision,
      artifact_revision: artifactRevision.length > 0 ? artifactRevision : null,
    },
  };
}

/**
 * 提交前展示的「决定与影响」。
 *
 * 影响必须写在按钮旁边而不是事后提示：`observe` 不推进跟踪项版本，所以提交成功后
 * 这条待决可能仍以新摘要留在列表里。不先说清楚，用户会把「还在」读成「没成功」。
 */
export function describeImpact(item: DecisionItem, action: string): string {
  const option = describeAction(action);
  const target = decisionRow(item).target;
  if (!option.here) {
    return (
      `本屏不代提交「${option.label}」：${option.note}。` +
      `从决策入口硬提交这个码会得到 422 DECISION_ACTION_UNSUPPORTED。`
    );
  }
  return (
    `提交后：宿主经既有观察写入记一条人工补证（来源 workbench-decision:${item.id}），` +
    `再按新证据重算目标 ${target} 的覆盖结论。跟踪项版本不变（当前 ${item.expected_revision}），` +
    `所以本条若还有别的缺口，会以新摘要继续留在列表——那不是提交失败。`
  );
}

/** 没有可提交动作时的说明：把「所需决定」原样摆在眼前，而不是给一个灰按钮。 */
export function noActionNote(item: DecisionItem): string {
  if (item.available_actions.length === 0) {
    return `本切片没有可提交的动作；先按「${item.required_decision}」在对应环节处理。`;
  }
  return `该条待决的动作都不在本屏受理：${actionOptions(item)
    .map((option) => `${option.label}（${option.note}）`)
    .join("；")}`;
}

/**
 * 空列表的两种说法。
 *
 * 空列表只说明「按当前授权看不到」，不说明「没有风险」。加了项目过滤时还要说清
 * 「是这个项目下没有」——否则用户会以为整个系统都干净。
 */
export function emptyDecisions(hasProjectFilter: boolean): string {
  return hasProjectFilter
    ? "该项目下没有你可看的待决。换项目，或确认是否已经有人把缺口补齐——空列表不等于「没有风险」。"
    : "当前没有可见的待决。空列表不等于「没有风险」——只等于「按当前授权看不到需要你决定的事」。";
}

/** 回执：`dispatched=false` 只可能是同键重放，不该被读成「什么都没发生」。 */
export function describeDecisionReceipt(response: WorkbenchDecisionResponse): string {
  const head = response.replayed ? "同一幂等键重放" : "已受理";
  return `${head} · 待决 ${response.decision_id} · 动作 ${response.action} · ${
    response.dispatched ? "本次记了一笔观察" : "本次未再写"
  }`;
}

/** 修订冲突（409）：界面据此刷新，而不是把冲突说成「保存失败请重试」。 */
export function isRevisionConflict(error: unknown): boolean {
  return error instanceof ApiError && error.status === 409;
}

/**
 * 提交失败的三条去路：修订冲突（409）、授权被拒（401/403/404）、回包丢失。
 *
 * 这三件事长得像「保存失败」，但要做的事完全不同：
 *
 * 1. **冲突**：这条待决在你打开之后被改过。宿主回 409 时带了两个修订号，界面据此说清
 *    「你手上是哪一版、现在是哪一版」，然后刷新列表，**请用户重新决定**。绝不把新修订
 *    填回表单替你重提——那就成了「界面自行放行」。
 * 2. **授权被拒**：宿主对「不存在」与「无权」给同一个答复（`BOD_NOT_FOUND`），所以界面
 *    不能把 404 解释成「你被撤权了」。能做的是：按当前授权刷新视图，然后如实说「这条不在
 *    当前可见列表里」。
 * 3. **回包丢失**：请求可能到了宿主、也可能没到。唯一安全的查询方式是**拿同一把幂等键
 *    重发**——宿主命中回执会回 `replayed=true`（且在 1.11 起 `dispatched=false`），
 *    不会写第二笔。所以这一支要保住键、钉住内容，绝不换键重试。
 *
 * 判断全在这里，组件只做状态与画法；`node --test` 直接覆盖。
 */

import { ApiError } from "./api.js";
import type { DecisionForm } from "./screen32.js";
import type { DecisionItem, DecisionRevisionConflict } from "./generated/api.js";

/** 一次提交的去路。`other` 是宿主按稳定码拒绝的其它情况（如 422）：照原样展示原因。 */
export type SubmitFailure = "conflict" | "denied" | "lost-reply" | "other";

/**
 * 把异常归类。
 *
 * - `409` → 冲突。宿主用这个码专门表示「预期修订与当前不一致」。
 * - `401/403/404` → 授权被拒。404 在这个宿主上同时承担「看不见」与「不存在」，
 *   所以这一支不区分两者，文案也不许替宿主区分。
 * - `BOD_RESPONSE_NOT_JSON`、5xx、以及根本不是 `ApiError` 的异常（`fetch` 断网、DNS、
 *   CORS 预检失败）→ 回包丢失。请求可能已经被受理，只是我们没读到回执。
 * - 其余（422 之类）→ 宿主明确拒绝且没有写入，按错误码展示即可。
 */
export function classifySubmitFailure(error: unknown): SubmitFailure {
  if (error instanceof ApiError) {
    if (error.status === 409) {
      return "conflict";
    }
    if (error.status === 401 || error.status === 403 || error.status === 404) {
      return "denied";
    }
    if (error.code === "BOD_RESPONSE_NOT_JSON" || error.status >= 500) {
      return "lost-reply";
    }
    return "other";
  }
  // `fetch` 自身抛错时没有 HTTP 状态可言：可能是请求没发出去，也可能是响应在回来的路上丢了。
  // 两者都只能按「回包丢失」处理——按「没发出去」处理会怂恿用户换键重发，那才是重复决定。
  return "lost-reply";
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * 读 409 体。读不出结构就回 `null`——**不猜**：拿空串拼一句「现在是 」比不给差异更糟。
 */
export function readRevisionConflict(error: unknown): DecisionRevisionConflict | null {
  if (!(error instanceof ApiError) || error.status !== 409) {
    return null;
  }
  const body = error.payload;
  if (!isRecord(body)) {
    return null;
  }
  const decisionId = body.decision_id;
  const expected = body.expected_revision;
  const current = body.current_revision;
  if (
    typeof decisionId !== "string" ||
    typeof expected !== "string" ||
    typeof current !== "string" ||
    expected.length === 0 ||
    current.length === 0
  ) {
    return null;
  }
  return {
    error: typeof body.error === "string" ? body.error : "DECISION_REVISION_CONFLICT",
    decision_id: decisionId,
    expected_revision: expected,
    current_revision: current,
  };
}

/** 「界面不会替你重提」这句话要出现在冲突提示里，而不是只写在代码注释里。 */
export const NO_SELF_RESUBMIT = "界面不会把新修订填回去替你重提：要不要按新摘要再决定，由你按一次。";

/**
 * 冲突出现在用户眼前的那一段话。
 *
 * `refreshed` 是刷新列表的结果：`false` 表示刷新没落地（期间有更新的刷新，或刷新失败）。
 * 这时不能说「列表已刷新，请按新摘要重新决定」——列表上可能还是旧的摘要。
 */
export function describeRevisionConflict(
  conflict: DecisionRevisionConflict | null,
  refreshed: boolean,
): string {
  const head =
    conflict === null
      ? "DECISION_REVISION_CONFLICT：宿主拒绝了这次提交，但没有给出可比对的修订值。"
      : `DECISION_REVISION_CONFLICT：这条待决在你打开之后被改过（你手上是修订 ${conflict.expected_revision}，现在是 ${conflict.current_revision}）。`;
  const tail = refreshed
    ? "列表已刷新，请按新摘要重新决定；刚才填的内容还留着。"
    : "列表刷新没有落地（期间有更新的刷新，或刷新失败）：先点「同步列表」，再按新摘要决定。";
  return `${head}${tail}${NO_SELF_RESUBMIT}`;
}

/**
 * 授权被拒之后的话。
 *
 * 宿主对「不存在」与「无权」同答，所以这里**不写**「你已被撤权」这种断言；能确定的事实只有
 * 「宿主按当前授权拒了这次提交」和「刷新后这条还在不在列表里」。
 */
export function describeAuthorityLoss(error: unknown, stillListed: boolean): string {
  const code = error instanceof ApiError ? error.code : "BOD_API_DENIED";
  const head =
    `提交被宿主拒绝（${code}）：你的权限可能变了，也可能这条已不在你的可见范围。` +
    "宿主对「不存在」与「无权」给同一个答复，界面不替它区分。";
  const tail = stillListed
    ? "已按当前授权刷新列表，该条仍在列表里：核对内容后可以重新提交（刚才那次没有写入）。"
    : "已按当前授权刷新列表，该条已不在列表里——不要重试，先确认你还能看见它。";
  return `${head}${tail}`;
}

/** 一次提交的钉住信息：键与内容签名。回包丢失后靠它判断「还是不是同一次提交」。 */
export interface PendingAttempt {
  readonly key: string;
  readonly signature: string;
}

/**
 * 内容签名。
 *
 * 含键本身：表单被改过时 `DecisionScreen` 会清键，于是同一次尝试的签名必然变——
 * 「改了内容再提交」与「原样重发」必须能被分开，否则后者会被当成前者而永远发不出去。
 */
export function attemptSignature(
  item: DecisionItem,
  form: DecisionForm,
  key: string,
): string {
  return JSON.stringify([
    item.id,
    item.expected_revision,
    key,
    form.action.trim(),
    form.note.trim(),
    form.observedAt.trim(),
    form.digest.trim(),
    form.revision.trim(),
    form.artifactRevision.trim(),
  ]);
}

/** 回包丢失后这次提交还能怎么走。 */
export type PendingPlan = "clean" | "retry-same" | "changed";

/**
 * - `clean`：没有悬着的提交，正常提交。
 * - `retry-same`：内容与键都没变，再按一次就是「查询原提交」。
 * - `changed`：内容变了。这时重发会变成第二次决定，必须先明确放弃原来那次。
 */
export function planPendingAttempt(
  pending: PendingAttempt | null,
  currentSignature: string,
): PendingPlan {
  if (pending === null) {
    return "clean";
  }
  return pending.signature === currentSignature ? "retry-same" : "changed";
}

/** 按钮文字随状态变：同一颗按钮，在悬着的提交上做的是「查询」而不是「再提交一次」。 */
export const SUBMIT_LABEL = "提交决定";
export const QUERY_LABEL = "查询原提交（同键重发）";

/** 回包丢失的说明。三种状态各有各的话，不能合并成一句「网络错误，请重试」。 */
export function describeLostReply(plan: PendingPlan): string {
  switch (plan) {
    case "retry-same":
      return (
        "没收到宿主的回包（请求可能已受理，也可能没到）。" +
        `按「${QUERY_LABEL}」会用同一把幂等键重发：宿主命中回执就回「重放」，不会再记第二笔。`
      );
    case "changed":
      return (
        "没收到宿主的回包，而内容已经改过。现在重发会变成第二次决定——" +
        "要么把内容改回去再查询，要么明确放弃原提交、重新填写。"
      );
    default:
      return "";
  }
}

/** 放弃原提交的按钮文字。按下去就是「明知可能重复，仍然要重新填」。 */
export const ABANDON_LABEL = "放弃原提交，重新填写";

/** 放弃之后要告诉用户的事：这不是撤销，那条提交可能已经落地。 */
export const ABANDON_NOTE =
  "放弃只清掉本页记住的键，不撤销宿主那边可能已经受理的那一次；要确认结果，先同步列表。";

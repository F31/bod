/**
 * 四类宿主处置的界面语义（规格 §二之五·1、§3.2）。
 *
 * 处置是**宿主**给的事实（`DecisionItem.disposition`），不是界面从 `kind` 推出来的：
 * 同为 `send-blocked`，可能靠补证、也可能靠重装草稿；客户关心的是「这件事是自动办完了、
 * 还是得我动手、还是结果没着落」。宿主没给的（缺省，或给了一个界面不认识的码）一律当
 * 未知——按 `kind` 猜一个类别，等于替宿主声称它做过处置。
 *
 * 这一层不 import 任何会 import 回来的模块：`screen32` 与 `card` 都用它，它只用
 * `ActionOption` 的形状（type-only import，编译后不留运行时依赖）。
 */

import type { ActionOption } from "./screen32.js";

export type Disposition = "auto-decided" | "auto-evidence" | "manual" | "reconcile";

const KNOWN: readonly Disposition[] = [
  "auto-decided",
  "auto-evidence",
  "manual",
  "reconcile",
];

/** 只认这四个值。空串、缺省、别的码都返回 `null`（未知）。 */
export function readDisposition(raw: string | null | undefined): Disposition | null {
  const value = (raw ?? "").trim();
  return KNOWN.find((known) => known === value) ?? null;
}

const LABELS: Record<Disposition, string> = {
  "auto-decided": "自动决定",
  "auto-evidence": "自动补证",
  manual: "人工裁定",
  reconcile: "待决对账",
};

export function dispositionLabel(disposition: Disposition | null): string {
  return disposition === null ? "处置类别未知" : LABELS[disposition];
}

/**
 * 「直接重发」这一类动作码。
 *
 * 按宿主码判定，不按按钮文案：文案会变，码不会。`send` 是宿主唯一的对外发码。
 */
const RESEND_CODES: readonly string[] = ["send", "resend", "resend-send"];

export function isResend(actionCode: string): boolean {
  return RESEND_CODES.includes(actionCode.trim());
}

/**
 * 对账处置下，直接重发必须从选项里**消失**。
 *
 * 只写一句「不建议重发」不叫隐藏：按钮还在，点下去就是第二次外发。所以这里改的是
 * 选项集合本身，首行动词、默认动作、可提交闸门都跟着它走。
 */
export function visibleActions(
  disposition: Disposition | null,
  options: readonly ActionOption[],
): readonly ActionOption[] {
  return disposition === "reconcile"
    ? options.filter((option) => !isResend(option.code))
    : options;
}

/** 人工裁定的三列。顺序固定：补资料 → 批准动作 → 签署目标。 */
export type ManualBucket = "evidence" | "approve" | "signoff";

const BUCKETS: Record<string, ManualBucket> = {
  observe: "evidence",
  "link-source": "evidence",
  draft: "approve",
  send: "approve",
  sign: "signoff",
  "sign-off": "signoff",
  signoff: "signoff",
};

export const BUCKET_TITLES: Record<ManualBucket, string> = {
  evidence: "补资料",
  approve: "批准动作",
  signoff: "签署目标",
};

export interface ManualSplit {
  readonly bucket: ManualBucket;
  readonly title: string;
  readonly actions: readonly ActionOption[];
}

/**
 * 把动作按「补资料 / 批准动作 / 签署目标」分列。
 *
 * 三列**都返回**，空列也返回：接口说「分列」，就不该让某一列因为没动作而消失——
 * 消失会让人以为这一类不存在，而事实是「这一条不需要它」。
 *
 * 不认识的码不进任何一列（它们会出现在「其他选项」里），不硬塞一个桶。
 */
export function splitManual(options: readonly ActionOption[]): readonly ManualSplit[] {
  const buckets: ManualBucket[] = ["evidence", "approve", "signoff"];
  return buckets.map((bucket) => ({
    bucket,
    title: BUCKET_TITLES[bucket],
    actions: options.filter((option) => BUCKETS[option.code] === bucket),
  }));
}

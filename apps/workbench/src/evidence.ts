/**
 * 证据戳的读法（2.2 判据：受限来源对无权者不泄露名称、地址、数量或更新时间）。
 *
 * 宿主已经把该裁的裁掉了：`restricted=true`、`source="restricted"`、`observed_at=""`。
 * 界面这一层的责任是**不要把它读回来**——不猜「大概是哪个连接器」，不把空时间写成
 * 「刚刚」，也不在通知正文里换个说法复述一遍。
 *
 * 三个出口刻意分开：
 * - `describeEvidenceStamp` 给页面上的每一行；
 * - `evidenceSummary` 给辅助文本（读屏、空态说明）；
 * - `evidenceNotice` 给通知正文。
 *
 * 三处都用同一份裁剪判断，避免「页面对了、通知里漏了」。
 */

import type { EvidenceStamp } from "./generated/api.js";

export interface EvidenceLine {
  readonly text: string;
  readonly unknown: boolean;
  readonly restricted: boolean;
}

/** 受限来源的措辞。不含类别、地址、时间，也不含「可能有多少个」这类推断钩子。 */
export const RESTRICTED_EVIDENCE_TEXT =
  "来源受限：类别、地址与更新时间不向当前主体披露";

function contentLabel(stamp: EvidenceStamp): string {
  switch (stamp.content_kind) {
    case "execution-report":
      return "执行端报告";
    case "test-result":
      return "测试结果";
    case "customer-environment-observation":
      return "客户环境观测";
    case "customer-signoff":
      return "客户签收";
    default:
      return "未分类";
  }
}

function isRestricted(stamp: EvidenceStamp): boolean {
  return stamp.restricted === true;
}

/** 页面一行。受限时只保留修订号——那是核对结论必须的东西，宿主也没有裁掉它。 */
export function describeEvidenceStamp(stamp: EvidenceStamp): EvidenceLine {
  const revision = stamp.revision.trim() || "（修订未知）";
  if (isRestricted(stamp)) {
    return {
      text: `证据 ${revision} · ${RESTRICTED_EVIDENCE_TEXT}`,
      unknown: false,
      restricted: true,
    };
  }
  const source = stamp.source.trim();
  const at = stamp.observed_at.trim();
  if (source === "" || at === "") {
    return {
      text: `证据 ${revision} · 来源或观察时间未知（宿主未给出）`,
      unknown: true,
      restricted: false,
    };
  }
  return {
    text: `证据 ${revision} · 来源 ${source} · 内容 ${contentLabel(stamp)} · 观察于 ${at}`,
    unknown: false,
    restricted: false,
  };
}

/**
 * 辅助文本。
 *
 * 全部受限时**不写条数**：条数也是来源信息的一部分。只写「有证据、但不披露来源与
 * 时间」——这比「0 条」诚实，也比「3 条」少说一件事。
 */
export function evidenceSummary(stamps: readonly EvidenceStamp[]): string {
  if (stamps.length === 0) {
    return "这条交付还没有证据记录；「没有记录」不等于「没有问题」";
  }
  const restricted = stamps.filter(isRestricted).length;
  if (restricted === stamps.length) {
    return "有证据记录，但来源与更新时间不向当前主体披露";
  }
  if (restricted === 0) {
    return `共 ${stamps.length} 条证据，来源与时间可核对`;
  }
  return `共 ${stamps.length} 条证据，其中 ${restricted} 条的来源与更新时间不向当前主体披露`;
}

/** 通知正文。比辅助文本更短，同样不带受限来源的任何细节。 */
export function evidenceNotice(stamps: readonly EvidenceStamp[]): string {
  if (stamps.length === 0) {
    return "证据：暂无";
  }
  const restricted = stamps.filter(isRestricted).length;
  if (restricted === stamps.length) {
    return "证据：来源与更新时间不披露";
  }
  return `证据：${stamps.length} 条（${restricted} 条来源受限）`;
}

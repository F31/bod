/**
 * 屏幕 3.3–3.4「交付物详情」的纯逻辑：三态分列、更正时间线、空列表与不可给结论的文案。
 *
 * 两件事必须写在这里而不是模板里：
 * 1. **三件事分开**。规格要求「执行完成 / 测试通过 / 现场生效 MUST 分列」。
 *    模板里合成一个「状态」很容易，合成之后就再也看不出「外部已完成、现场仍是旧版」，
 *    而这恰恰是最需要被看见的一种交付状态。
 * 2. **没有来源的话不说**。客户签收现在有独立回执；签收不等于「已使用」，
 *    也不等于内部接受。没有回执时明确写缺失，不用部署观察或内部验收补齐。
 *
 * 不依赖 Vue：`node --test` 直接覆盖这些判断。
 */

import type {
  CorrectionEntry,
  DeliverableDetail,
  DeliverableItem,
  TargetDetail,
} from "./generated/api.js";

/** 交付物列表的一行（`DeliverableItem` 本身没有摘要文字，文案在这里定）。 */
export interface DeliverableRow {
  readonly trackingId: string;
  readonly projectId: string;
  readonly customerId: string;
  readonly environment: string;
  readonly deploymentUnit: string;
  readonly verdictLabel: string;
  readonly reason?: string;
}

const VERDICT_LABELS: Record<string, string> = {
  covered: "已覆盖",
  "pending-verification": "待核实",
  "pending-install": "待安装回执",
  stale: "结论已陈旧",
  unknown: "结论未知",
};

const VERIFICATION_LABELS: Record<string, string> = {
  passed: "测试通过",
  failed: "测试未通过",
  unknown: "验证无结论",
};

const DEPLOYMENT_LABELS: Record<string, string> = {
  observed: "现场已观察",
  "rolled-back": "现场已回滚",
  "not-observed": "现场未观察",
};

const REVIEW_LABELS: Record<string, string> = {
  prepared: "评审已备好",
  "pending-review": "评审被阻，待处理",
};

export function verdictLabel(code: string): string {
  return VERDICT_LABELS[code] ?? `未知结论（${code}）`;
}

export function verificationLabel(code: string): string {
  return VERIFICATION_LABELS[code] ?? `未知验证结论（${code}）`;
}

export function deploymentLabel(code: string): string {
  return DEPLOYMENT_LABELS[code] ?? `未知现场状态（${code}）`;
}

/**
 * 列表 → 行。列表为空时返回空数组；空态文案由 `emptyDeliverables` 给，
 * 不在这里编一句「暂无数据」了事——「没有可见目标」与「还没导入」是两件事。
 */
export function deliverableRow(item: DeliverableItem): DeliverableRow {
  return {
    trackingId: item.tracking_id,
    projectId: item.project_id,
    customerId: item.customer_id,
    environment: item.environment,
    deploymentUnit: item.deployment_unit ?? "整个环境",
    // 列表行没有 `reason` 时不给空串：空串会被读成「有原因但没写」。
    verdictLabel: verdictLabel(item.verdict),
    ...(item.reason ? { reason: item.reason } : {}),
  };
}

export function deliverableRows(items: readonly DeliverableItem[]): DeliverableRow[] {
  return items.map(deliverableRow);
}

/** 空列表的两种说法，按调用方给的上下文选一种。 */
export function emptyDeliverables(hasProjectFilter: boolean): string {
  return hasProjectFilter
    ? "该项目下没有你可看的交付物目标；换项目或确认导入是否完成。"
    : "当前没有你可看的交付物目标。先到「交办」导入制品或提交，再来这里看结果。";
}

/** 三态里的一行。`state` 只用于样式，`text` 是给人看的完整句子。 */
export interface StateLine {
  readonly key: "distribution" | "verification" | "field";
  readonly title: string;
  readonly text: string;
  readonly tone: "ok" | "warn" | "neutral";
}

export interface TargetCard {
  readonly customerId: string;
  readonly environment: string;
  readonly deploymentUnit: string;
  readonly verdict: string;
  readonly reason?: string;
  readonly artifact: string;
  readonly lines: readonly StateLine[];
  /** 现场没生效时，界面上不许出现「客户已使用」。 */
  readonly customerUsedClaim: false;
  readonly claimNote: string;
  /** 客户签收回执；没有就明确写没有。 */
  readonly acceptance: string;
  /** 附件元数据；没有就明确写没有。 */
  readonly attachments: string;
}

/**
 * 一个目标的详情卡片。
 *
 * 三行永远都在：没有分发就不显示分发那行，会让「还没分发」看起来像「不需要分发」。
 */
export function targetCard(detail: TargetDetail): TargetCard {
  const distribution = detail.distribution;
  const field = detail.field;
  const verification = detail.verification;
  const artifact = detail.artifact;

  const distributionLine: StateLine = distribution
    ? {
        key: "distribution",
        title: "分发（执行入口）",
        text: `已受理：${distribution.accepted_by} 于 ${distribution.accepted_at} 交给通道 ${distribution.channel}；制品版本 ${distribution.artifact_revision}；${REVIEW_LABELS[distribution.review] ?? distribution.review}${
          distribution.block_reason ? `（${distribution.block_reason}）` : ""
        }`,
        tone: distribution.review === "pending-review" ? "warn" : "ok",
      }
    : {
        key: "distribution",
        title: "分发（执行入口）",
        text: "尚未受理任何分发；这一项没有事实，不是「不需要」。",
        tone: "neutral",
      };

  const verificationLine: StateLine = {
    key: "verification",
    title: "测试通过",
    text:
      verification.conclusion === "passed"
        ? `测试通过${verification.evidence_revision ? `（依据 ${verification.evidence_revision}）` : ""}`
        : verification.conclusion === "failed"
          ? "测试未通过"
          : "验证没有结论（待验证或已豁免都算没有结论，豁免不等于验过）",
    tone:
      verification.conclusion === "passed"
        ? "ok"
        : verification.conclusion === "failed"
          ? "warn"
          : "neutral",
  };

  const fieldLine: StateLine = {
    key: "field",
    title: "现场生效",
    text:
      field.deployment === "observed"
        ? `现场 ${field.revision ?? "（版本未记录）"} 已观察于 ${field.observed_at ?? "（时间未记录）"}${
            field.installation
              ? `；安装回执：${field.installation.by} 于 ${field.installation.at}${
                  field.installation.authorized ? "" : "（未授权，不计入证据）"
                }`
              : ""
          }`
        : field.deployment === "rolled-back"
          ? `现场已回滚（${field.observed_at ?? "（时间未记录）"}）：回滚是新的观察，不是「没发生过」`
          : "现场尚无部署观察；也没有安装回执，因此不能说已生效。",
    tone: field.deployment === "observed" ? "ok" : "warn",
  };

  const receipts = detail.acceptance_receipts ?? [];
  const acceptance =
    receipts.length === 0
      ? "没有客户签收回执；不用部署观察、内部接受或外发回执替代。"
      : receipts
          .map(
            (receipt) =>
              `${receipt.signer}${receipt.signer_role ? `（${receipt.signer_role}）` : ""} 于 ${receipt.accepted_at} 签收 ${receipt.artifact_revision}（${receipt.digest}）`,
          )
          .join("；");
  const attachments = detail.attachments ?? [];
  const attachmentText =
    attachments.length === 0
      ? "没有附件引用；附件不是内部接受，也不是覆盖证据。"
      : attachments
          .map(
            (item) =>
              `${item.file_name}（${item.content_type}，${item.size_bytes} 字节，${item.content_digest.slice(0, 12)}…）于 ${item.uploaded_at}`,
          )
          .join("；");
  const claimNote =
    receipts.length > 0
      ? `有 ${receipts.length} 条客户签收回执；签收是客户事实，不等于「已使用」或内部已接受。`
      : field.deployment === "observed"
        ? "现场已观察，但没有客户签收回执：可以说「已部署到现场」，不能说「客户已验收使用」。"
        : "现场未生效且没有客户签收回执：不得给出「客户已使用」的验收回执。";

  return {
    customerId: detail.target.customer_id,
    environment: detail.target.environment,
    deploymentUnit: detail.target.deployment_unit ?? "整个环境",
    verdict: verdictLabel(detail.verdict),
    ...(detail.reason ? { reason: detail.reason } : {}),
    artifact: artifact
      ? `制品 ${artifact.revision ?? "（版本未记录）"} · ${artifact.digest}`
      : "没有带摘要的观察：制品的版本与摘要都无从说起。",
    lines: [distributionLine, verificationLine, fieldLine],
    customerUsedClaim: false,
    claimNote,
    acceptance,
    attachments: attachmentText,
  };
}

export function targetCards(detail: DeliverableDetail): TargetCard[] {
  return detail.targets.map(targetCard);
}

/** 时间线的一行：当时的版本 + 当前适用性。 */
export interface TimelineRow {
  readonly correctionId: string;
  readonly operation: string;
  readonly decidedAt: string;
  readonly reason: string;
  readonly versionNote: string;
  readonly applicability: "current" | "superseded";
  readonly applicabilityNote: string;
  readonly affected: string;
  readonly replacement?: string;
}

/**
 * 更正时间线，**新的在前**。
 *
 * 「当时版本」用被更正的发送意图的文本修订与证据修订，不是跟踪项今天的版本：
 * 后者会把旧结论说成是按今天的证据得出的。
 */
export function timelineRows(detail: DeliverableDetail): TimelineRow[] {
  const rows = detail.corrections.map((entry) => timelineRow(entry));
  // 稳定排序：判定时刻相同就保持契约里给出的先后（接口已按 decided_at 升序）。
  return rows.slice().reverse();
}

function timelineRow(entry: CorrectionEntry): TimelineRow {
  const versionNote =
    entry.previous_text_revision > 0
      ? `当时依据：文本 v${entry.previous_text_revision} · 证据 ${entry.previous_evidence_revision}`
      : "当时版本未知：被更正的发送意图已不在快照里，不拿今天的版本冒充";
  return {
    correctionId: entry.correction_id,
    operation: entry.operation === "supersede" ? "替代" : "撤回",
    decidedAt: entry.decided_at,
    reason: entry.reason,
    versionNote,
    applicability: entry.applicability,
    applicabilityNote:
      entry.applicability === "current"
        ? "当前适用：没有更晚的更正动过这些目标"
        : "已被后来的更正取代：原判定仍留在时间线里，不是被删掉",
    affected: entry.affected
      .map((target) =>
        [target.customer_id, target.environment, target.deployment_unit ?? "整个环境"].join(" / "),
      )
      .join("、"),
    ...(entry.replacement_draft_id ? { replacement: entry.replacement_draft_id } : {}),
  };
}

/** 待对账条目。空数组时给一句明确的「没有」，而不是留白。 */
export function reconciliationRows(detail: DeliverableDetail): string[] {
  return detail.pending_reconciliation.length > 0
    ? detail.pending_reconciliation.slice()
    : ["没有待对账条目：发送意图都不在评审或对账态。"];
}

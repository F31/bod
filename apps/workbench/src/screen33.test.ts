import assert from "node:assert/strict";
import { test } from "node:test";

import type { DeliverableDetail, DeliverableItem, TargetDetail } from "./generated/api.js";
import type { TargetCard } from "./screen33.js";
import {
  deliverableRows,
  deploymentLabel,
  emptyDeliverables,
  reconciliationRows,
  targetCards,
  timelineRows,
  verificationLabel,
} from "./screen33.js";

/**
 * 夹具用**宿主真实返回的形状**：字段名与可选性都以 `generated/api.ts` 为准，
 * 改契约后这里会先编译失败，而不是在运行时静默取到 undefined。
 *
 * 两客户共享同一个制品（同一个 digest、同一个 revision），正是规格里那个场景：
 * 同一制品被两个目标引用时，各目标的验收与回执必须独立呈现。
 */
function detail(): DeliverableDetail {
  const targetA: TargetDetail = {
    target: { customer_id: "customer-a", environment: "prod" },
    verdict: "covered",
    artifact: { revision: "rev-1", digest: "sha256:aaa" },
    distribution: {
      dispatch_id: "disp-a",
      channel: "deploy",
      artifact_revision: "rev-1",
      accepted_by: "user-dev",
      accepted_at: "2026-11-21T00:33:20Z",
      review: "prepared",
    },
    verification: { conclusion: "passed", evidence_revision: "rev-1" },
    field: {
      deployment: "observed",
      revision: "rev-a",
      observed_at: "2026-11-20T00:00:00Z",
    },
  };
  const targetB: TargetDetail = {
    target: { customer_id: "customer-b", environment: "prod" },
    verdict: "pending-install",
    reason: "缺安装回执",
    artifact: { revision: "rev-1", digest: "sha256:aaa" },
    verification: { conclusion: "passed", evidence_revision: "rev-1" },
    field: { deployment: "not-observed" },
  };
  return {
    tracking_id: "tracking-1",
    project_id: "project-1",
    version: 5,
    targets: [targetA, targetB],
    corrections: [
      {
        correction_id: "cor-1",
        operation: "withdraw",
        reason: "依据撤回：现场是旧版",
        decided_at: "2026-11-21T00:00:00Z",
        previous_send_intent_id: "si-1",
        previous_text_revision: 2,
        previous_evidence_revision: "rev-1",
        affected: [{ customer_id: "customer-a", environment: "prod" }],
        applicability: "superseded",
      },
      {
        correction_id: "cor-2",
        operation: "supersede",
        reason: "改用新依据重发",
        decided_at: "2026-11-22T00:00:00Z",
        previous_send_intent_id: "si-1",
        previous_text_revision: 2,
        previous_evidence_revision: "rev-1",
        replacement_draft_id: "draft-1",
        affected: [{ customer_id: "customer-a", environment: "prod" }],
        applicability: "current",
      },
    ],
    pending_reconciliation: [],
  };
}

const row = (items: readonly DeliverableItem[]) => deliverableRows(items);

/** 下标访问在 `noUncheckedIndexedAccess` 下是 `T | undefined`；缺项就要立刻失败。 */
function at<T>(list: readonly T[], index: number): T {
  const value = list[index];
  assert.ok(value !== undefined, `缺第 ${index} 项（共 ${list.length} 项）`);
  return value;
}
const item = (over: Partial<DeliverableItem>): DeliverableItem => ({
  tracking_id: "tracking-1",
  project_id: "project-1",
  customer_id: "customer-a",
  environment: "prod",
  verdict: "covered",
  ...over,
});

test("三态分列：外部已完成而现场未观察时，两句话同时出现且互相不掩盖", () => {
  const a = at(targetCards(detail()), 0);
  const b = at(targetCards(detail()), 1);
  const keys = (card: TargetCard) => card.lines.map((line) => line.key);
  assert.deepEqual(keys(a), ["distribution", "verification", "field"], "三行必须都在");
  assert.deepEqual(keys(b), ["distribution", "verification", "field"]);

  const fieldOfB = b.lines.find((line) => line.key === "field");
  const verificationOfB = b.lines.find((line) => line.key === "verification");
  assert.match(verificationOfB?.text ?? "", /测试通过/);
  assert.match(fieldOfB?.text ?? "", /现场尚无部署观察/);
  assert.equal(fieldOfB?.tone, "warn", "现场没观察必须显眼，不能和通过混在一起");
});

test("共享制品不互相借用：甲的现场结论不落到乙身上", () => {
  const a = at(targetCards(detail()), 0);
  const b = at(targetCards(detail()), 1);
  const fieldOfA = a.lines.find((line) => line.key === "field");
  const fieldOfB = b.lines.find((line) => line.key === "field");
  assert.match(fieldOfA?.text ?? "", /rev-a/);
  assert.ok(!/rev-a/.test(fieldOfB?.text ?? ""), "乙不能借用甲的部署版本");
  assert.equal(b.verdict, "待安装回执");
});

test("现场未生效时不给「客户已使用」，且把理由写出来", () => {
  const b = at(targetCards(detail()), 1);
  assert.equal(b.customerUsedClaim, false);
  assert.match(b.claimNote, /不得给出「客户已使用」/);

  // 现场已观察也只能说部署，不能说验收：本仓没有客户回执来源。
  const a = at(targetCards(detail()), 0);
  assert.match(a.claimNote, /没有客户签收回执/);
});

test("没有分发时要显式说「没有事实」，而不是省略这一行", () => {
  const b = at(targetCards(detail()), 1);
  const distribution = b.lines.find((line) => line.key === "distribution");
  assert.match(distribution?.text ?? "", /尚未受理任何分发/);
  assert.match(distribution?.text ?? "", /不是「不需要」/);
});

test("回滚的文案不能说成「没发生过」，也不能算作现场生效", () => {
  const withRollback = detail();
  const target = at(withRollback.targets, 1);
  target.field = { deployment: "rolled-back", observed_at: "2026-11-23T00:00:00Z" };
  const card = at(targetCards(withRollback), 1);
  const field = card.lines.find((line) => line.key === "field");
  assert.match(field?.text ?? "", /已回滚/);
  assert.match(field?.text ?? "", /不是「没发生过」/);
  assert.equal(field?.tone, "warn");
});

test("两个客户的目标各自成卡，顺序沿用契约", () => {
  const cards = targetCards(detail());
  assert.deepEqual(
    cards.map((card) => card.customerId),
    ["customer-a", "customer-b"],
  );
});

test("时间线新的在前，并且保留每条当时的版本", () => {
  const rows = timelineRows(detail());
  assert.deepEqual(
    rows.map((entry) => entry.correctionId),
    ["cor-2", "cor-1"],
  );
  const latest = at(rows, 0);
  const older = at(rows, 1);
  assert.equal(latest.operation, "替代");
  assert.equal(latest.applicability, "current");
  assert.equal(
    latest.versionNote,
    "当时依据：文本 v2 · 证据 rev-1",
    "当时版本要逐字吻合：多带一句「跟踪项当前 v5」就是在拿今天的版本冒充当时",
  );
  assert.match(older.applicabilityNote, /已被后来的更正取代/);
  assert.equal(latest.replacement, "draft-1");
  assert.equal(older.replacement, undefined, "撤回没有替代草稿时不该出现空串");
});

test("被更正的意图不在快照里时，说「当时版本未知」而不是拿今天的版本冒充", () => {
  const withoutIntent = detail();
  withoutIntent.corrections = [
    {
      correction_id: "cor-9",
      operation: "withdraw",
      reason: "依据撤回",
      decided_at: "2026-11-21T00:00:00Z",
      previous_send_intent_id: "si-gone",
      previous_text_revision: 0,
      previous_evidence_revision: "",
      affected: [{ customer_id: "customer-a", environment: "prod" }],
      applicability: "current",
    },
  ];
  const only = at(timelineRows(withoutIntent), 0);
  assert.match(only.versionNote, /当时版本未知/);
  assert.ok(!/v0/.test(only.versionNote));
});

test("待对账为空时给明确的一句话，不留白", () => {
  assert.deepEqual(reconciliationRows(detail()), [
    "没有待对账条目：发送意图都不在评审或对账态。",
  ]);
  const withNotes = detail();
  withNotes.pending_reconciliation = ["发送意图 si-2 停在 reconciling（通道 deploy）：渠道无幂等"];
  assert.equal(reconciliationRows(withNotes).length, 1);
});

test("空列表的两种说法区分「没导入」与「被项目过滤掉」", () => {
  assert.match(emptyDeliverables(false), /先到「交办」/);
  assert.match(emptyDeliverables(true), /换项目/);
});

test("列表行不给「有原因但没写」的空串", () => {
  assert.equal(at(row([item({})]), 0).reason, undefined);
  assert.equal(at(row([item({ reason: "缺安装回执" })]), 0).reason, "缺安装回执");
  assert.equal(row([]).length, 0);
});

test("枚举文案表覆盖契约里的每个取值，未收录的码照实显示而不是猜", () => {
  assert.equal(verificationLabel("passed"), "测试通过");
  assert.equal(verificationLabel("failed"), "测试未通过");
  assert.equal(verificationLabel("unknown"), "验证无结论");
  assert.equal(deploymentLabel("observed"), "现场已观察");
  assert.equal(deploymentLabel("rolled-back"), "现场已回滚");
  assert.equal(deploymentLabel("not-observed"), "现场未观察");
  assert.match(deploymentLabel("something-new"), /未知现场状态（something-new）/);
});

// 关于「字段名漂移」这条不再单独写用例：`screen33.ts` 的字段全部来自
// `generated/api.ts` 的具名类型，改名后 `vue-tsc` 直接编译失败（6.3 已实跑证明过），
// 而生成物与契约的一致性由 `[G-1c]` 守。这里再读一遍 JSON 只会多一条依赖文件路径的脆断言。

test("附件按目标显示；没有附件也明确说没有", () => {
  const withAttachment = detail();
  const target = withAttachment.targets[0];
  assert.ok(target);
  target.attachments = [
    {
      attachment_id: "mat-1",
      target: { customer_id: "customer-a", environment: "prod" },
      file_name: "run.log",
      content_type: "text/plain",
      size_bytes: 11,
      content_digest: "a".repeat(64),
      uploaded_at: "2026-12-07T00:00:00Z",
    },
  ];
  const cards = targetCards(withAttachment);
  const a = cards[0];
  const b = cards[1];
  assert.ok(a && b);
  assert.match(a.attachments, /run.log/);
  assert.match(a.attachments, /11 字节/);
  assert.match(b.attachments, /没有附件引用/);
});

test("客户签收按目标显示；没有回执就说没有", () => {
  const withReceipt = detail();
  const target = withReceipt.targets[0];
  assert.ok(target);
  target.acceptance_receipts = [
    {
      receipt_id: "rcpt-1",
      target: { customer_id: "customer-a", environment: "prod" },
      artifact_revision: "rev-1",
      digest: "sha256:aaa",
      accepted_at: "2026-11-21T00:40:00Z",
      signer: "customer-a",
      signer_role: "owner",
      note: "确认可用",
    },
  ];
  const cards = targetCards(withReceipt);
  const a = cards[0];
  const b = cards[1];
  assert.ok(a && b);
  assert.match(a.acceptance, /customer-a/);
  assert.match(a.acceptance, /rev-1/);
  assert.match(a.claimNote, /1 条客户签收回执/);
  assert.match(b.acceptance, /没有客户签收回执/);
  assert.match(b.acceptance, /不用部署观察/);
});

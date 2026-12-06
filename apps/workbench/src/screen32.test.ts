/**
 * 屏幕 3.2 的纯逻辑用例。
 *
 * 这里的夹具值与宿主 4.2 / 4.3 的用例**是同一份**：`store_with_two_projects` 里的
 * `trk-a` / `t-a` / `user-dev`、`resource_version = 1`、投影出的
 * `coverage:trk-a:t-a`。`screen32-observe.json` 就是本屏真实装配出来的请求体，
 * `crates/bod-app` 侧有一条用例把它原样喂给 `submit_workbench_decision`——
 * 两边共用一个文件，字段改名时不会各测各的绿。
 */
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { ApiError } from "./api.js";
import {
  actionOptions,
  buildDecisionSubmission,
  decisionRow,
  describeAction,
  describeDecisionReceipt,
  describeImpact,
  emptyDecisions,
  isObservedAt,
  isRevisionConflict,
  kindLabel,
  noActionNote,
  ownerLabel,
  submittableActions,
} from "./screen32.js";
import type { DecisionForm } from "./screen32.js";
import type { DecisionItem } from "./generated/api.js";

function coverageItem(overrides: Partial<DecisionItem> = {}): DecisionItem {
  return {
    id: "coverage:trk-a:t-a",
    kind: "coverage",
    project_id: "project-1",
    subject: "customer-a/prod",
    summary: "覆盖结论待核实",
    blocking_actor: "user-dev",
    required_decision: "补齐观察或验收证据后重新判定覆盖",
    available_actions: ["observe"],
    expected_revision: "1",
    tracking_id: "trk-a",
    customer_id: "customer-a",
    environment: "prod",
    revision: null,
    timeline: [],
    // 3.1 前置：待决条目现在必带上下文引用；夹具默认「查过、没有」。
    context_refs: { state: "absent" },
    timeline_headline: "待裁定，接续未开始",
    ...overrides,
  };
}

function form(overrides: Partial<DecisionForm> = {}): DecisionForm {
  return {
    action: "observe",
    note: "复验：现场版本 3.5.2，界面已修复",
    observedAt: "2026-12-01T10:00:00Z",
    digest: "",
    revision: "",
    artifactRevision: "",
    ...overrides,
  };
}

test("与宿主 4.2/4.3 同一夹具：装配出的请求体就是仓库里的那份 JSON", () => {
  const built = buildDecisionSubmission(coverageItem(), form(), "dec-coverage-trk-a-t-a");
  assert.equal(built.ok, true);
  if (!built.ok) {
    return;
  }
  const shared = JSON.parse(
    readFileSync(new URL("../testdata/screen32-observe.json", import.meta.url), "utf8"),
  ) as unknown;
  assert.deepEqual(
    built.value,
    shared,
    "screen32-observe.json 与本屏装配结果不一致：改字段要两边一起改",
  );
});

test("对账条目即使列了 send 也提交不出去：闸门与呈现用同一个处置值", () => {
  const item = coverageItem({
    id: "send-unknown:si-9",
    kind: "send-unknown",
    available_actions: ["send"],
    disposition: "reconcile",
  });
  const built = buildDecisionSubmission(item, form({ action: "send" }), "k-9");
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /不得直接重发/);
  assert.match(built.error, /第二次外发/);

  // 这条闸只挡重发：同一条目换成 observe 照旧放行。
  const observe = buildDecisionSubmission(
    { ...item, available_actions: ["observe", "send"] },
    form(),
    "k-10",
  );
  assert.equal(observe.ok, true);
});

test("没有摘要与制品修订时发 null，不声称版本时 revision 是空串", () => {
  // 两条相反的默认值：`digest` / `artifact_revision` 可空，空串会被当成「摘要就是空」；
  // `revision` 的契约默认值是空串，它正好表示「不声称版本」。
  const built = buildDecisionSubmission(coverageItem(), form(), "k-1");
  assert.equal(built.ok, true);
  if (!built.ok) {
    return;
  }
  assert.equal(built.value.digest, null);
  assert.equal(built.value.artifact_revision, null);
  assert.equal(built.value.revision, "");
});

test("填了摘要与版本就原样带上，不被默认值吃掉", () => {
  const built = buildDecisionSubmission(
    coverageItem(),
    form({ digest: "sha256:workbench", revision: "rev-a", artifactRevision: "release-42" }),
    "k-2",
  );
  assert.equal(built.ok, true);
  if (!built.ok) {
    return;
  }
  assert.equal(built.value.digest, "sha256:workbench");
  assert.equal(built.value.revision, "rev-a");
  assert.equal(built.value.artifact_revision, "release-42");
});

test("动作不在该条待决的候选里就挡下来，并报出宿主的拒绝码", () => {
  const built = buildDecisionSubmission(coverageItem(), form({ action: "send" }), "k-3");
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /DECISION_ACTION_NOT_ALLOWED/);
});

test("本屏只受理 observe：draft 明说去交办页，而不是发出去等 422", () => {
  const item = coverageItem({ available_actions: ["observe", "draft"] });
  const option = actionOptions(item).find((entry) => entry.code === "draft");
  assert.equal(option?.here, false);
  assert.deepEqual(
    submittableActions(item).map((entry) => entry.code),
    ["observe"],
  );

  const built = buildDecisionSubmission(item, form({ action: "draft" }), "k-4");
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /交办页/);
});

test("人工补证必须有备注", () => {
  const built = buildDecisionSubmission(coverageItem(), form({ note: "   " }), "k-5");
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /EmptyManualEvidenceNote/);
});

test("没有可比对的修订时提前说明：这条不在本屏提交", () => {
  const built = buildDecisionSubmission(
    coverageItem({ expected_revision: "" }),
    form(),
    "k-6",
  );
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /修订/);
});

test("观察时刻按宿主的 RFC 3339 形态校验，+0800 这种写法要挡", () => {
  assert.equal(isObservedAt("2026-12-01T10:00:00Z"), true);
  assert.equal(isObservedAt("2026-12-01T10:00:00.123Z"), true);
  assert.equal(isObservedAt("2026-12-01T18:00:00+08:00"), true);
  assert.equal(isObservedAt("2026-12-01T18:00:00+0800"), false, "宿主只收带冒号的偏移");
  assert.equal(isObservedAt("2026-12-01 18:00:00"), false);
  assert.equal(isObservedAt(""), false);

  const built = buildDecisionSubmission(coverageItem(), form({ observedAt: "2026-12-01 10:00" }), "k-7");
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /观察时刻/);
});

test("缺少幂等键就拒绝，理由指向重试语义", () => {
  const built = buildDecisionSubmission(coverageItem(), form(), " ");
  assert.equal(built.ok, false);
  if (built.ok) {
    return;
  }
  assert.match(built.error, /幂等键/);
});

test("列表行给齐项目、目标、阻塞、责任人、所需决定", () => {
  const row = decisionRow(coverageItem());
  assert.equal(row.project, "project-1");
  assert.equal(row.target, "customer-a/prod");
  assert.equal(row.summary, "覆盖结论待核实");
  assert.equal(row.owner, "user-dev");
  assert.equal(row.required, "补齐观察或验收证据后重新判定覆盖");
  assert.equal(row.kind, "覆盖待核实");
});

test("没有客户目标的条目退回用 subject，不编空目标", () => {
  const row = decisionRow(
    coverageItem({
      id: "send-unknown:intent-1",
      kind: "send-unknown",
      subject: "intent-1",
      customer_id: null,
      environment: null,
      available_actions: [],
    }),
  );
  assert.equal(row.target, "intent-1");
  assert.equal(row.kind, "回执未知");
});

test("责任人哨兵 unassigned 显示成未指派", () => {
  assert.equal(ownerLabel("unassigned"), "未指派");
  assert.equal(ownerLabel("  "), "未指派");
  assert.equal(ownerLabel("ops-1"), "ops-1");
});

test("未知动作码与未知种类不假装认识", () => {
  const option = describeAction("confirm_stop");
  assert.equal(option.here, false);
  assert.equal(option.label, "confirm_stop");
  assert.equal(kindLabel("brand-new"), "brand-new");
});

test("影响文案说清「版本不变、可能仍在列表」", () => {
  const text = describeImpact(coverageItem(), "observe");
  assert.match(text, /workbench-decision:coverage:trk-a:t-a/);
  assert.match(text, /版本不变/);
  assert.match(text, /留在列表/);
  assert.match(text, /customer-a\/prod/);
});

test("非本屏动作的影响文案直接说明会得到 422", () => {
  const text = describeImpact(coverageItem({ available_actions: ["draft"] }), "draft");
  assert.match(text, /DECISION_ACTION_UNSUPPORTED/);
});

test("没有可提交动作时把所需决定摆出来", () => {
  const item = coverageItem({
    kind: "case",
    available_actions: [],
    required_decision: "核实外部结果；未确认前保留风险占用",
  });
  assert.match(noActionNote(item), /核实外部结果/);
  assert.deepEqual(submittableActions(item), []);
});

test("回执区分把「重放」与「本次未再写」讲明白", () => {
  const replay = describeDecisionReceipt({
    decision_id: "coverage:trk-a:t-a",
    action: "observe",
    replayed: true,
    dispatched: false,
  });
  assert.match(replay, /重放/);
  assert.match(replay, /本次未再写/);

  const first = describeDecisionReceipt({
    decision_id: "coverage:trk-a:t-a",
    action: "observe",
    replayed: false,
    dispatched: true,
  });
  assert.match(first, /已受理/);
});

test("只有 409 才算修订冲突：422 不该触发刷新", () => {
  assert.equal(isRevisionConflict(new ApiError(409, "DECISION_REVISION_CONFLICT")), true);
  assert.equal(isRevisionConflict(new ApiError(422, "DECISION_ACTION_NOT_ALLOWED")), false);
  assert.equal(isRevisionConflict(new Error("network")), false);
});

test("空列表的两种说法都不许读成「没有风险」", () => {
  const all = emptyDecisions(false);
  const filtered = emptyDecisions(true);

  for (const text of [all, filtered]) {
    assert.match(text, /不等于「没有风险」/, `空列表不能暗示系统干净：${text}`);
  }
  // 加了过滤时必须说清「是这个项目下没有」，否则会被读成全局干净。
  assert.match(filtered, /该项目下/);
  assert.ok(!all.includes("该项目下"), "没有过滤就不要提「该项目」");
});

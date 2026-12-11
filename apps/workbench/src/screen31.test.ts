import test from "node:test";
import assert from "node:assert/strict";

import {
  ASSIGNMENT_KINDS,
  describeImpactPreview,
  impactPreviewPath,
  buildAssignment,
  buildDraft,
  buildObservation,
  buildSend,
  describeAssignment,
  describeDraft,
  describeObservation,
  describeSend,
  isOpenKind,
  toTargets,
} from "./screen31.js";
import type { AssignmentForm, DraftForm, ObservationForm, TargetInput } from "./screen31.js";
import type {
  DeliveryObservationResponse,
  DraftResponse,
  TargetRef,
  WorkbenchAssignmentResponse,
} from "./generated/api.js";

const target: TargetInput = { customerId: "acme", environment: "prod", deploymentUnit: "" };

function artifactForm(overrides: Partial<AssignmentForm> = {}): AssignmentForm {
  return {
    kind: "import-artifact",
    projectId: "project-1",
    acceptance: "登录偶发 500",
    targets: [target],
    connectionId: "gh-1",
    objectType: "pull-request",
    objectId: "PR_kw318",
    url: "acme/web#318",
    gitPath: "",
    gitRef: "",
    ...overrides,
  };
}

function draftForm(overrides: Partial<DraftForm> = {}): DraftForm {
  return { purpose: "fixed-notice", text: "已按约定修复", gaps: "", recipients: "", ...overrides };
}

const draft: DraftResponse = {
  draft_id: "draft-1",
  revision: 3,
  evidence_revision: "ev-7",
  status: "draft",
  created_at: "2026-12-01T00:00:00Z",
  tracking_id: "trk-1",
  target_id: "target-a",
  version: 2,
  authored_by: "user-dev",
};

test("闸门名单与宿主一致：只有 import-artifact 与 import-git 开放", () => {
  const open = ASSIGNMENT_KINDS.filter((kind) => kind.open).map((kind) => kind.value);
  assert.deepEqual(open, ["import-artifact", "import-git"]);
  assert.equal(isOpenKind("requirement"), false);
  assert.equal(isOpenKind("import-git"), true);
  // 未开放的类型必须给出原因，否则界面只能显示一个灰按钮。
  for (const kind of ASSIGNMENT_KINDS.filter((item) => !item.open)) {
    assert.ok(kind.note.length > 0, `${kind.value} 缺不可用原因`);
  }
});

test("未开放类型在装配层就被拒，不靠界面藏按钮", () => {
  const built = buildAssignment(artifactForm({ kind: "requirement" }), "2026-12-01T00:00:00Z", "k-1");
  assert.equal(built.ok, false);
  if (!built.ok) {
    assert.match(built.error, /只接受已有成果导入/);
  }
});

test("目标缺客户或环境时指出是第几行", () => {
  const built = toTargets([target, { customerId: "", environment: "prod", deploymentUnit: "" }]);
  assert.equal(built.ok, false);
  if (!built.ok) {
    assert.match(built.error, /目标 2/);
  }
  assert.equal(toTargets([]).ok, false);
});

test("制品导入的请求体带来源、观察时刻与幂等键", () => {
  const built = buildAssignment(artifactForm(), "2026-12-01T08:00:00Z", "k-assign-1");
  assert.equal(built.ok, true);
  if (!built.ok) {
    return;
  }
  assert.equal(built.value.kind, "import-artifact");
  assert.equal(built.value.idempotency_key, "k-assign-1");
  assert.equal(built.value.source?.observed_at, "2026-12-01T08:00:00Z");
  assert.equal(built.value.source?.object_id, "PR_kw318");
  assert.equal(built.value.targets?.[0]?.customer_id, "acme");
  // 部署单元留空要显式 null：空串会被宿主当成一个名字为空的部署单元。
  assert.equal(built.value.targets?.[0]?.deployment_unit, null);
});

test("制品导入缺来源标识时报错，而不是发一个空 source 出去", () => {
  const built = buildAssignment(artifactForm({ objectId: "  " }), "2026-12-01T00:00:00Z", "k-1");
  assert.equal(built.ok, false);
  if (!built.ok) {
    assert.match(built.error, /对象标识/);
  }
});

test("没有幂等键时拒绝装配：重试不能变成第二次导入", () => {
  const built = buildAssignment(artifactForm(), "2026-12-01T00:00:00Z", "   ");
  assert.equal(built.ok, false);
});

test("Git 导入要求连接、路径与引用三项", () => {
  const base = artifactForm({ kind: "import-git", gitPath: "/repo", gitRef: "HEAD" });
  assert.equal(buildAssignment(base, "2026-12-01T00:00:00Z", "k-1").ok, true);
  for (const missing of ["connectionId", "gitPath", "gitRef"] as const) {
    const built = buildAssignment(
      { ...base, [missing]: "" },
      "2026-12-01T00:00:00Z",
      "k-1",
    );
    assert.equal(built.ok, false, `${missing} 缺了仍装配成功`);
  }
});

test("草稿在收件人留空时省略字段，填了才拆成数组", () => {
  const empty = buildDraft(draftForm(), {
    customer_id: "acme",
    environment: "prod",
    deployment_unit: null,
  });
  assert.equal(empty.ok, true);
  if (empty.ok) {
    assert.equal("recipients" in empty.value, false, "留空必须省略，不能发空数组");
    assert.equal(empty.value.evidence_revision, "", "证据修订由宿主派生，这里如实留空");
  }

  const filled = buildDraft(draftForm({ recipients: "a@example.com, b@example.com" }), {
    customer_id: "acme",
    environment: "prod",
    deployment_unit: null,
  });
  assert.equal(filled.ok, true);
  if (filled.ok) {
    assert.deepEqual(filled.value.recipients, ["a@example.com", "b@example.com"]);
  }
});

test("提交回传已审的两个修订并带幂等键", () => {
  const built = buildSend(draft, "channel-local", "k-send-1");
  assert.equal(built.ok, true);
  if (built.ok) {
    assert.equal(built.value.text_revision, 3);
    assert.equal(built.value.evidence_revision, "ev-7");
    assert.equal(built.value.target_channel, "channel-local");
    assert.equal(built.value.idempotency_key, "k-send-1");
  }
  assert.equal(buildSend(draft, "", "k").ok, false);
  assert.equal(buildSend(draft, "channel-local", "").ok, false);
});

test("回执文案把宿主引用、修订与「未提交」写在明面上", () => {
  const assignment: WorkbenchAssignmentResponse = {
    kind: "import-artifact",
    tracking_id: "trk-1",
    created: true,
    version: 4,
  };
  assert.match(describeAssignment(assignment), /trk-1/);
  assert.match(describeAssignment(assignment), /修订 4/);
  assert.match(describeAssignment({ ...assignment, created: false }), /同一幂等键/);

  assert.match(describeDraft(draft), /draft-1/);
  assert.match(describeDraft(draft), /未提交/);
  assert.match(describeDraft(draft), /不产生出站/);

  assert.match(
    describeSend({
      send_intent_id: "intent-1",
      registered: true,
      delivery_status: "unknown",
      draft_id: "draft-1",
      text_revision: 3,
      evidence_revision: "ev-7",
      target_channel: "channel-local",
      replayed: true,
    }),
    /同一幂等键重放/,
  );
});

const targetRef: TargetRef = { customer_id: "acme", environment: "prod", deployment_unit: null };

function observationForm(overrides: Partial<ObservationForm> = {}): ObservationForm {
  return { trackingId: "trk-1", note: "现场核对：prod 已返回 200", ...overrides };
}

test("补证装配成人工观察：不挂来源修订、不做成部署观察", () => {
  const built = buildObservation(
    observationForm(),
    targetRef,
    "2026-12-01T00:00:00Z",
    "k-obs-1",
  );
  assert.equal(built.ok, true);
  if (!built.ok) {
    return;
  }
  assert.equal(built.value.kind, "manual-evidence");
  assert.equal(built.value.source_kind, "manual");
  assert.equal(built.value.source.object_type, "manual");
  assert.equal(built.value.tracking_id, "trk-1");
  // 人工补证的依据在 note 里：给一个 `source_revision` 会要求那一行已经在库里，
  // 而 HTTP 导入不写它（报告 §五）——补证必须能独立成立。
  assert.equal(built.value.source_revision, undefined);
  assert.equal(built.value.revision, "");
  assert.equal(built.value.note, "现场核对：prod 已返回 200");
  assert.equal(built.value.source_sequence, 1);
  assert.deepEqual(built.value.targets, [targetRef]);
});

test("补证缺跟踪项或缺依据时不发请求，并说明原因", () => {
  const noTracking = buildObservation(
    observationForm({ trackingId: "  " }),
    targetRef,
    "2026-12-01T00:00:00Z",
    "k",
  );
  assert.equal(noTracking.ok, false);
  if (!noTracking.ok) {
    assert.match(noTracking.error, /跟踪项/);
  }

  const noNote = buildObservation(
    observationForm({ note: "   " }),
    targetRef,
    "2026-12-01T00:00:00Z",
    "k",
  );
  assert.equal(noNote.ok, false);
  if (!noNote.ok) {
    assert.match(noNote.error, /核对依据/);
  }

  assert.equal(buildObservation(observationForm(), targetRef, "2026-12-01T00:00:00Z", "").ok, false);
  assert.equal(buildObservation(observationForm(), targetRef, "  ", "k").ok, false);
});

test("补证回执写清落在哪个目标、结论有没有变，不替人宣布已生效", () => {
  const response: DeliveryObservationResponse = {
    observation_id: "obs-1",
    target_id: "target-a",
    version: 5,
    applied: false,
    authorized: true,
    recorded: true,
    replayed: false,
    affected_targets: [],
  };
  const text = describeObservation(response);
  assert.match(text, /obs-1/);
  assert.match(text, /target-a/);
  assert.match(text, /修订 5/);
  assert.match(text, /证据不足以改判/);
  assert.match(describeObservation({ ...response, applied: true }), /已按新证据重算/);
  assert.match(describeObservation({ ...response, replayed: true }), /同键重放/);
});


test("影响预览文案不把空候选写成没有影响，并明确没有差异事实源", () => {
  const view = {
    project_id: "p 1",
    work_package_revision: "wp-1",
    affected_targets: [],
    revalidation_targets: [],
    cost_basis: "unknown：没有成本事实源",
    unknowns: ["没有登记依赖边"],
  };
  const lines = describeImpactPreview(view);
  assert.match(lines.join("\n"), /不等于没有影响/);
  assert.match(lines.join("\n"), /没有登记依赖边/);
  assert.match(lines.join("\n"), /没有差异事实源/);
  assert.equal(
    impactPreviewPath("p 1", "wp/1"),
    "/api/v1/workbench/impact-previews?project_id=p%201&work_package_revision=wp%2F1",
  );
  assert.match(describeImpactPreview({ ...view, revision_diff: {
    compare_to: "wp-0",
    spec_revision: "spec-0 -> spec-1",
    acceptance_revision: "acc-0 -> acc-1",
    spec_changed: true,
    acceptance_changed: true,
    note: "只比较修订标识，不比较内容",
  } }).join("\n"), /只比较修订标识/);
});

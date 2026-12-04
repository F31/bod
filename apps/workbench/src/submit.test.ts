import test from "node:test";
import assert from "node:assert/strict";

import { ApiError } from "./api.js";
import type { DecisionItem } from "./generated/api.js";
import type { DecisionForm } from "./screen32.js";
import {
  ABANDON_NOTE,
  NO_SELF_RESUBMIT,
  QUERY_LABEL,
  attemptSignature,
  classifySubmitFailure,
  describeAuthorityLoss,
  describeLostReply,
  describeRevisionConflict,
  planPendingAttempt,
  readRevisionConflict,
} from "./submit.js";

function item(overrides: Partial<DecisionItem> = {}): DecisionItem {
  return {
    id: "coverage:trk-a:t-a",
    kind: "coverage",
    project_id: "project-1",
    subject: "trk-a",
    summary: "覆盖待核实：缺人工证据",
    required_decision: "补一条人工证据",
    expected_revision: "1",
    available_actions: ["observe"],
    blocking_actor: "unassigned",
    customer_id: "customer-a",
    environment: "prod",
    tracking_id: "trk-a",
    ...overrides,
  };
}

function form(overrides: Partial<DecisionForm> = {}): DecisionForm {
  return {
    action: "observe",
    note: "授权范围：验收条款；复验依据：现场核对",
    observedAt: "2026-11-29T15:00:00Z",
    digest: "sha256:workbench",
    revision: "",
    artifactRevision: "",
    ...overrides,
  };
}

test("409 是冲突，401/403/404 是授权被拒，5xx 与非 JSON 是回包丢失", () => {
  assert.equal(
    classifySubmitFailure(new ApiError(409, "DECISION_REVISION_CONFLICT")),
    "conflict",
  );
  for (const status of [401, 403, 404]) {
    assert.equal(classifySubmitFailure(new ApiError(status, "BOD_NOT_FOUND")), "denied");
  }
  assert.equal(
    classifySubmitFailure(new ApiError(502, "BOD_RESPONSE_NOT_JSON")),
    "lost-reply",
  );
  assert.equal(classifySubmitFailure(new ApiError(500, "BOD_INTERNAL")), "lost-reply");
  // fetch 自己抛错：没有状态码。按「回包丢失」处理，否则会被当成「没发出去」而怂恿换键重发。
  assert.equal(classifySubmitFailure(new TypeError("Failed to fetch")), "lost-reply");
  // 422 是宿主明确拒绝且没有写入：不是冲突，也不是回包丢失。
  assert.equal(
    classifySubmitFailure(new ApiError(422, "DECISION_ACTION_NOT_ALLOWED")),
    "other",
  );
});

test("409 体读得出两个修订号，读不出结构时不猜", () => {
  const conflict = readRevisionConflict(
    new ApiError(409, "DECISION_REVISION_CONFLICT", undefined, {
      error: "DECISION_REVISION_CONFLICT",
      decision_id: "coverage:trk-a:t-a",
      expected_revision: "1",
      current_revision: "2",
    }),
  );
  assert.ok(conflict);
  assert.equal(conflict.decision_id, "coverage:trk-a:t-a");
  assert.equal(conflict.expected_revision, "1");
  assert.equal(conflict.current_revision, "2");

  // 缺字段 / 空串 / 类型不对：一律 null。拿空串拼「现在是 」比不给差异更糟。
  assert.equal(readRevisionConflict(new ApiError(409, "DECISION_REVISION_CONFLICT")), null);
  assert.equal(
    readRevisionConflict(
      new ApiError(409, "DECISION_REVISION_CONFLICT", undefined, {
        decision_id: "d",
        expected_revision: "1",
      }),
    ),
    null,
  );
  assert.equal(
    readRevisionConflict(
      new ApiError(409, "DECISION_REVISION_CONFLICT", undefined, {
        decision_id: "d",
        expected_revision: "1",
        current_revision: 2,
      }),
    ),
    null,
  );
  // 不是 409 的体不看：避免把 422 的字段当成修订差异。
  assert.equal(
    readRevisionConflict(
      new ApiError(422, "DECISION_ACTION_NOT_ALLOWED", undefined, {
        decision_id: "d",
        expected_revision: "1",
        current_revision: "2",
      }),
    ),
    null,
  );
  assert.equal(readRevisionConflict(new TypeError("Failed to fetch")), null);
});

test("冲突提示同时说出两版修订，并明确不会替你重提", () => {
  const conflict = {
    error: "DECISION_REVISION_CONFLICT",
    decision_id: "coverage:trk-a:t-a",
    expected_revision: "1",
    current_revision: "2",
  };
  const refreshed = describeRevisionConflict(conflict, true);
  assert.match(refreshed, /修订 1/);
  assert.match(refreshed, /现在是 2/);
  assert.match(refreshed, /列表已刷新/);
  assert.ok(refreshed.includes(NO_SELF_RESUBMIT), refreshed);
  // 刷新没落地时不许说「列表已刷新」——列表上可能还是旧摘要。
  const stale = describeRevisionConflict(conflict, false);
  assert.ok(!stale.includes("列表已刷新"), stale);
  assert.match(stale, /同步列表/);
  // 没有可比对的修订值时不编数字。
  const unknown = describeRevisionConflict(null, true);
  assert.ok(!/\d/.test(unknown.replace(/DECISION_REVISION_CONFLICT/g, "")), unknown);
});

test("授权被拒只陈述「宿主拒绝了」与「刷新后还在不在」，不断言「你被撤权」", () => {
  const error = new ApiError(404, "BOD_NOT_FOUND");
  const still = describeAuthorityLoss(error, true);
  const gone = describeAuthorityLoss(error, false);
  for (const text of [still, gone]) {
    assert.ok(text.includes("BOD_NOT_FOUND"), text);
    assert.ok(!text.includes("你已被撤权"), text);
    assert.match(text, /可能/);
    assert.match(text, /已按当前授权刷新列表/);
  }
  assert.match(still, /仍在列表/);
  assert.match(gone, /不在列表/);
  assert.match(gone, /不要重试/);
});

test("回包丢失时同键重发是查询，改内容才需要先放弃原提交", () => {
  const target = item();
  const body = form();
  const pending = { key: "decide-1", signature: attemptSignature(target, body, "decide-1") };

  assert.equal(planPendingAttempt(null, "whatever"), "clean");
  assert.equal(planPendingAttempt(pending, pending.signature), "retry-same");
  // 任何一处内容变化（含表单改后被清掉的键）都算「另一次提交」。
  assert.equal(
    planPendingAttempt(pending, attemptSignature(target, form({ note: "改过的备注" }), "decide-1")),
    "changed",
  );
  assert.equal(
    planPendingAttempt(pending, attemptSignature(target, body, "decide-2")),
    "changed",
  );
  assert.equal(
    planPendingAttempt(pending, attemptSignature(item({ expected_revision: "2" }), body, "decide-1")),
    "changed",
  );

  const retry = describeLostReply("retry-same");
  assert.ok(retry.includes(QUERY_LABEL), retry);
  assert.match(retry, /重放/);
  assert.match(retry, /不会再记第二笔/);
  const changed = describeLostReply("changed");
  assert.match(changed, /第二次决定/);
  assert.equal(describeLostReply("clean"), "");
  // 放弃那句话必须点明「不撤销宿主那边可能已受理的那一次」。
  assert.match(ABANDON_NOTE, /不撤销/);
});

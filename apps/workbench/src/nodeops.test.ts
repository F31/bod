import test from "node:test";
import assert from "node:assert/strict";

import { buildAssignment, intentDecisionBody, parseProjectIds } from "./nodeops.js";

test("项目集合去空去重且保持输入顺序", () => {
  assert.deepEqual(parseProjectIds(" p-1, p-2\np-1  "), ["p-1", "p-2"]);
});

test("允许裁定必须带到期时间，拒绝不带", () => {
  const allow = intentDecisionBody("allow", 5, 1_700_000_000_000);
  assert.equal(allow.decision, "allow");
  assert.ok(allow.allow_expires_at);
  const deny = intentDecisionBody("deny", 5, 1_700_000_000_000);
  assert.equal(deny.allow_expires_at, undefined);
});

test("任务入队请求必须带项目、适配器、工作包与基线", () => {
  const missing = buildAssignment({
    projectId: "",
    adapterId: "a",
    workPackageId: "wp",
    workPackageRevision: "1",
    baseRevision: "abc",
    pathHint: "",
    instructions: "",
    isolation: "process",
    allowedPaths: "svc/**",
    allowedActions: "file.write",
  });
  assert.equal(missing.ok, false);
  const built = buildAssignment({
    projectId: "p",
    adapterId: "a",
    workPackageId: "wp",
    workPackageRevision: "1",
    baseRevision: "abc",
    pathHint: "svc",
    instructions: "写一个文件",
    isolation: "process",
    allowedPaths: "svc/**",
    allowedActions: "file.write terminal.exec",
  });
  assert.equal(built.ok, true);
  if (built.ok) {
    assert.equal(built.value.work_package_revision, 1);
    assert.equal((built.value.workspace as { path_hint?: string }).path_hint, "svc");
    const scope = built.value.scope as { allowed_paths: string[]; allowed_actions: string[] };
    assert.deepEqual(scope.allowed_paths, ["svc/**"]);
    assert.deepEqual(scope.allowed_actions, ["file.write", "terminal.exec"]);
  }
});

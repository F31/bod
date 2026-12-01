import test from "node:test";
import assert from "node:assert/strict";

import { decideListLoad } from "./listview.js";
import type { ListDecision } from "./listview.js";

interface Row {
  id: string;
}

const row = (id: string): Row => ({ id });
const idOf = (item: Row): string => item.id;

/** 一个「数据已经落回」的结局。 */
function fresh(items: Row[]) {
  return { state: "fresh" as const, value: { items, total: items.length } };
}

const failed = { state: "failed" as const, error: new Error("boom") };
const stale = { state: "stale" as const };

function decide(
  outcome: ReturnType<typeof fresh> | typeof failed | typeof stale,
  next: string,
  committed: string,
  selection: string | null,
): ListDecision<Row> {
  return decideListLoad<Row>({ outcome, next, committed, selection, idOf });
}

test("过期响应整份丢弃：不给出任何可写的内容", () => {
  const decision = decide(stale, "project-b", "project-a", "d-1");
  assert.equal(decision.write, "none");
  assert.equal(decision.outcome, "stale");
  assert.ok(!("commit" in decision), "stale 不许带走可写的列表");
  assert.ok(!("error" in decision), "stale 不许带走错误");
});

test("失败只写错误，不动数据，也不改「当前视图」", () => {
  const decision = decide(failed, "project-b", "project-a", null);
  assert.equal(decision.write, "error");
  assert.ok(!("commit" in decision), "失败时列表还是上一份，不能连提交一起给");
});

test("同项目刷新：不算换项目，选中项还在就不许清", () => {
  const decision = decide(fresh([row("d-1"), row("d-2")]), "project-a", "project-a", "d-1");
  assert.equal(decision.write, "all");
  if (decision.write !== "all") {
    return;
  }
  assert.equal(decision.commit.projectChanged, false);
  assert.equal(decision.commit.selectionGone, false);
  assert.equal(decision.commit.committedProject, "project-a");
  assert.equal(decision.commit.total, 2);
});

test("换项目：当前视图跟着数据走，选中作废", () => {
  const decision = decide(fresh([row("d-9")]), "project-b", "project-a", "d-1");
  assert.equal(decision.write, "all");
  if (decision.write !== "all") {
    return;
  }
  assert.equal(decision.commit.projectChanged, true);
  assert.equal(decision.commit.committedProject, "project-b");
  // 选中项在新列表里不存在 → 必须作废，否则详情会挂着上一个项目的行。
  assert.equal(decision.commit.selectionGone, true);
});

test("换项目但与旧选中同 id：两个判断互不冒充", () => {
  const decision = decide(fresh([row("d-1")]), "project-b", "project-a", "d-1");
  if (decision.write !== "all") {
    assert.fail("应当是提交");
    return;
  }
  assert.equal(decision.commit.projectChanged, true, "项目确实换了");
  assert.equal(decision.commit.selectionGone, false, "但这一行还在，不能顺手清掉");
});

test("没有选中时不报「选中项没了」", () => {
  const decision = decide(fresh([]), "project-a", "project-a", null);
  if (decision.write !== "all") {
    assert.fail("应当是提交");
    return;
  }
  assert.equal(decision.commit.selectionGone, false);
});

test("空列表是一个正常的提交：空 items 与 0 总数", () => {
  const decision = decide(fresh([]), "", "", "d-1");
  if (decision.write !== "all") {
    assert.fail("应当是提交");
    return;
  }
  assert.deepEqual(decision.commit.items, []);
  assert.equal(decision.commit.total, 0);
  assert.equal(decision.commit.committedProject, "");
  // 列表空了，原来选中的那行确实没了。
  assert.equal(decision.commit.selectionGone, true);
});

test("清除项目过滤（b → 全部可见）也算换视图", () => {
  const decision = decide(fresh([row("d-1")]), "", "project-b", null);
  if (decision.write !== "all") {
    assert.fail("应当是提交");
    return;
  }
  assert.equal(decision.commit.projectChanged, true);
  assert.equal(decision.commit.committedProject, "");
});

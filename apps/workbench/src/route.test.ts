/**
 * 限域链接路由的用例。
 *
 * 这里覆盖的不是「字符串怎么切」，而是三条会出事的语义：
 * 1. 链接不带授权含义（`listQuery` 只产出 `project_id`，解析不为项目点赞）；
 * 2. 上下文切换要作废在途（`planRoute` 的返回值必须真的能救下界面）；
 * 3. 定向只在可见列表里找（找不到就说不找不到，不为它单独请求）。
 */
import test from "node:test";
import assert from "node:assert/strict";

import { createLatest } from "./latest.js";
import {
  DEFAULT_ENTRY,
  ENTRY_LABELS,
  ENTRIES,
  formatHash,
  isEntry,
  isTargetable,
  listQuery,
  locateTarget,
  parseHash,
  planRoute,
  sameRoute,
} from "./route.js";
import type { HashRoute } from "./route.js";

function route(overrides: Partial<HashRoute> = {}): HashRoute {
  return { entry: "decisions", project: "", target: "", ...overrides };
}

test("每个入口都有标签，且标签表与入口表一一对应", () => {
  assert.equal(ENTRIES.length, Object.keys(ENTRY_LABELS).length);
  for (const entry of ENTRIES) {
    assert.ok(ENTRY_LABELS[entry].length > 0, `${entry} 缺标签`);
    assert.ok(isEntry(entry));
  }
  assert.equal(isEntry("billing"), false);
});

test("只给有「某一条」的入口留 target", () => {
  assert.equal(isTargetable("decisions"), true);
  assert.equal(isTargetable("deliverables"), true);
  assert.equal(isTargetable("assign"), false);
  assert.equal(isTargetable("nodes"), false);
  assert.equal(isTargetable("settings"), false);
});

test("解析带项目的待决链接", () => {
  const parsed = parseHash("#/decisions?project=project-1");
  assert.deepEqual(parsed.route, {
    entry: "decisions",
    project: "project-1",
    target: "",
  });
  assert.deepEqual(parsed.notices, []);
});

test("空 hash 是「刚打开」，回落默认入口且不报警", () => {
  for (const raw of ["", "#", "#/", "  "]) {
    const parsed = parseHash(raw);
    assert.equal(parsed.route.entry, DEFAULT_ENTRY, raw);
    assert.deepEqual(parsed.notices, [], raw);
  }
});

test("不认识的入口回落并说明：静默回落会让人以为分享的就是这一页", () => {
  const parsed = parseHash("#/billing?project=p");
  assert.equal(parsed.route.entry, DEFAULT_ENTRY);
  // 项目照旧保留：换页面不该顺手丢掉定位条件。
  assert.equal(parsed.route.project, "p");
  assert.deepEqual(
    parsed.notices.map((notice) => notice.code),
    ["unknown-entry"],
  );
  assert.match(parsed.notices[0]?.text ?? "", /billing/);
});

test("交办页的链接带 target 会被丢掉并提示，而不是假装已定向", () => {
  const parsed = parseHash("#/assign?project=p&target=x");
  assert.equal(parsed.route.target, "");
  assert.deepEqual(
    parsed.notices.map((notice) => notice.code),
    ["target-unsupported"],
  );
});

test("陌生参数只提示一次，不影响定位", () => {
  const parsed = parseHash("#/deliverables?project=p&utm_source=a&utm_source=b");
  assert.deepEqual(parsed.route, {
    entry: "deliverables",
    project: "p",
    target: "",
  });
  assert.deepEqual(
    parsed.notices.map((notice) => notice.code),
    ["ignored-param"],
  );
  assert.match(parsed.notices[0]?.text ?? "", /utm_source/);
});

test("解析不校验项目是否存在：它分不出「没有」与「没权限」，也不该分", () => {
  // 这不是「不报错就行」——一旦解析器对某些 project 值多说一句，
  // 界面就有了一条判断「这个项目存不存在」的旁路。
  for (const project of ["project-1", "does-not-exist", "客户甲的私密项目"]) {
    const parsed = parseHash(`#/decisions?project=${encodeURIComponent(project)}`);
    assert.equal(parsed.route.project, project);
    assert.deepEqual(parsed.notices, [], project);
  }
});

test("序列化与解析往返：可定向入口保留项目与条目", () => {
  const cases: HashRoute[] = [
    route({ entry: "decisions", project: "project-1", target: "coverage:trk-a:t-a" }),
    route({ entry: "deliverables", project: "project-1", target: "trk-a" }),
    route({ entry: "assign", project: "project-1" }),
    route({ entry: "settings" }),
    route({ entry: "decisions" }),
  ];
  for (const before of cases) {
    const parsed = parseHash(formatHash(before));
    assert.deepEqual(parsed.route, before, formatHash(before));
    assert.deepEqual(parsed.notices, [], formatHash(before));
  }
});

test("不可定向入口即使内部塞了 target 也不写进链接", () => {
  assert.equal(formatHash(route({ entry: "assign", target: "x" })), "#/assign");
});

test("链接里的项目只有一条出路：`?project_id=`", () => {
  // 这一条是「链接不携带授权」的可断言形式：产出里没有第二个字段，
  // 也没有任何「跳过过滤」的开关。
  assert.equal(
    listQuery(route({ entry: "decisions", project: "project-1" })),
    "?project_id=project-1",
  );
  assert.equal(
    listQuery(route({ entry: "deliverables", project: "客户 甲/x" })),
    `?project_id=${encodeURIComponent("客户 甲/x")}`,
  );
  // 交办页不按项目过滤（项目由表单自己填），设置页没有项目维度。
  assert.equal(listQuery(route({ entry: "assign", project: "project-1" })), "");
  assert.equal(listQuery(route({ entry: "settings", project: "project-1" })), "");
  assert.equal(listQuery(route({ entry: "decisions" })), "");
});

test("路由比较按 trim 后的值：空白差异不算切换", () => {
  assert.equal(sameRoute(route({ project: " p " }), route({ project: "p" })), true);
  assert.equal(sameRoute(route({ project: "p" }), route({ project: "q" })), false);
  assert.equal(
    sameRoute(route({ entry: "decisions" }), route({ entry: "deliverables" })),
    false,
  );
});

test("换项目要重装上下文并清选中；只换 target 不重装", () => {
  const a = route({ project: "project-a" });
  const b = route({ project: "project-b" });
  const withTarget = route({ project: "project-b", target: "trk-b" });

  assert.deepEqual(planRoute(a, b), {
    entryChanged: false,
    projectChanged: true,
    targetChanged: false,
    remount: true,
    dropSelection: true,
  });

  assert.deepEqual(planRoute(b, withTarget), {
    entryChanged: false,
    projectChanged: false,
    targetChanged: true,
    remount: false,
    dropSelection: true,
  });

  // 同一路由重复应用（浏览器回到同一处的 hashchange）不该触发任何动作。
  const idle = planRoute(b, route({ project: " project-b " }));
  assert.equal(idle.remount, false);
  assert.equal(idle.dropSelection, false);
});

test("换入口也是重装：不同屏幕的列表不是同一份上下文", () => {
  const plan = planRoute(route({ entry: "decisions", project: "p" }), {
    entry: "deliverables",
    project: "p",
    target: "",
  });
  assert.equal(plan.entryChanged, true);
  assert.equal(plan.remount, true);
});

test("按计划作废后，旧项目的响应落回也不许写", async () => {
  const latest = createLatest();
  let releaseOld: (value: string) => void = () => {};
  const oldRequest = latest.run(
    () => new Promise<string>((resolve) => {
      releaseOld = resolve;
    }),
  );

  // 用户改项目：组件执行 planRoute 的结论。
  const plan = planRoute(
    route({ project: "project-a" }),
    route({ project: "project-b" }),
  );
  assert.equal(plan.remount, true);
  if (plan.remount) {
    latest.cancel();
  }

  releaseOld("按 project-a 筛出来的列表");
  assert.deepEqual(await oldRequest, { state: "stale" });

  // 新项目的请求照常落地。
  const fresh = await latest.run(async () => "按 project-b 筛出来的列表");
  assert.deepEqual(fresh, { state: "fresh", value: "按 project-b 筛出来的列表" });
});

test("反证：不做这一步，旧项目的响应会被当成当前列表", async () => {
  const latest = createLatest();
  let releaseOld: (value: string) => void = () => {};
  const oldRequest = latest.run(
    () => new Promise<string>((resolve) => {
      releaseOld = resolve;
    }),
  );

  // 同样的时序，但没有 cancel：界面已经写着 project-b，回来的却是 project-a。
  releaseOld("按 project-a 筛出来的列表");
  assert.deepEqual(await oldRequest, {
    state: "fresh",
    value: "按 project-a 筛出来的列表",
  });
});

test("定向只在可见列表里找：命中就选，找不到就说找不到", () => {
  const items = [{ id: "trk-a" }, { id: "trk-b" }];
  const idOf = (item: { id: string }) => item.id;

  assert.deepEqual(
    locateTarget(items, "trk-b", idOf, "deliverables"),
    { kind: "hit", item: { id: "trk-b" } },
  );

  const miss = locateTarget(items, "trk-hidden", idOf, "deliverables");
  assert.equal(miss.kind, "miss");
  if (miss.kind === "miss") {
    assert.match(miss.text, /不在当前可见列表/);
    // 这句话是判据：「不为它单独查询」，否则一次 GET 就能问出「这个 id 存在吗」。
    assert.match(miss.text, /不会为它单独查询/);
  }
});

test("空定向与不可定向入口都不定位", () => {
  const items = [{ id: "trk-a" }];
  const idOf = (item: { id: string }) => item.id;
  assert.equal(locateTarget(items, "", idOf, "deliverables").kind, "none");
  assert.equal(locateTarget(items, "trk-a", idOf, "assign").kind, "none");
});

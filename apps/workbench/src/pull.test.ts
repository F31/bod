import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import test from "node:test";

import {
  PULL_PROMISES,
  REMOVED_NOTE,
  describeLastSync,
  describeSync,
  diffRows,
  planResync,
  toVisibility,
} from "./pull.js";

interface Row {
  id: string;
  summary: string;
}

function rows(...pairs: [string, string][]): Row[] {
  return pairs.map(([id, summary]) => ({ id, summary }));
}

const idOf = (row: Row) => row.id;
const signature = (row: Row) => row.summary;

test("回前台才同步：hidden → visible 是 reload", () => {
  assert.equal(planResync("hidden", "visible"), "reload");
});

test("切走时不同步：visible → hidden 是 none", () => {
  // 切走时发请求等于在用户看不见时替他把数据取回来：既没用，也让
  // 「关闭后没有后台触达」这句承诺变得可疑。
  assert.equal(planResync("visible", "hidden"), "none");
});

test("一直可见时不同步：visible → visible 是 none", () => {
  assert.equal(planResync("visible", "visible"), "none");
});

test("一直隐藏时不同步：hidden → hidden 是 none", () => {
  assert.equal(planResync("hidden", "hidden"), "none");
});

test("中间态按不可见处理：prerender 不收窄成 visible", () => {
  assert.equal(toVisibility("prerender"), "hidden");
  assert.equal(toVisibility("visible"), "visible");
});

test("重复事件更新同一条：同标识不新增，只记更新", () => {
  const before = rows(["coverage:trk-a:t-1", "第一次观察仍缺摘要"]);
  const after = rows(["coverage:trk-a:t-1", "第二次观察仍缺摘要"]);
  const diff = diffRows(before, after, idOf, signature);
  assert.deepEqual(diff.added, []);
  assert.deepEqual(diff.updated, ["coverage:trk-a:t-1"]);
  assert.deepEqual(diff.removed, []);
  assert.equal(diff.unchanged, 0);
});

test("反证：同标识被当成新条目就会出现两条同一条待决", () => {
  // 这条说的是「不按标识合并会怎样」：界面上两行同一条，用户会以为有两件事要办。
  const before = rows(["coverage:trk-a:t-1", "旧摘要"]);
  const after = rows(["coverage:trk-a:t-1", "新摘要"]);
  const naive = [...before, ...after];
  assert.equal(naive.length, 2, "直接拼接就会重复");
  assert.equal(naive.filter((row) => row.id === "coverage:trk-a:t-1").length, 2);
});

test("新出现的条目记进 added，老的不算", () => {
  const before = rows(["a", "x"]);
  const after = rows(["a", "x"], ["b", "y"]);
  const diff = diffRows(before, after, idOf, signature);
  assert.deepEqual(diff.added, ["b"]);
  assert.deepEqual(diff.updated, []);
  assert.equal(diff.unchanged, 1);
});

test("上一份有、这一份没有的记进 removed，且不解释成已解决", () => {
  const before = rows(["a", "x"], ["b", "y"]);
  const after = rows(["a", "x"]);
  const diff = diffRows(before, after, idOf, signature);
  assert.deepEqual(diff.removed, ["b"]);
  assert.match(describeSync(diff), /移出 1 条/);
  assert.match(REMOVED_NOTE, /不表示已解决/);
});

test("同一份响应里重复的标识只算一次", () => {
  const after = rows(["a", "x"], ["a", "x"]);
  const diff = diffRows([], after, idOf, signature);
  assert.deepEqual(diff.added, ["a"]);
  assert.equal(diff.unchanged, 0);
});

test("没有变化时也说一句：不能让人以为按钮没生效", () => {
  const diff = diffRows(rows(["a", "x"]), rows(["a", "x"]), idOf, signature);
  assert.equal(describeSync(diff), "已同步：1 条均无变化");
});

test("四种变化一起出现时按「新增/更新/移出」报数", () => {
  const before = rows(["a", "x"], ["b", "y"], ["c", "z"]);
  const after = rows(["a", "x2"], ["c", "z"], ["d", "w"]);
  const diff = diffRows(before, after, idOf, signature);
  assert.equal(describeSync(diff), "已同步：新增 1 条、更新 1 条、移出 1 条（未变 1 条）");
});

test("最后同步时刻：从未同步与刚刚必须分开说", () => {
  assert.equal(describeLastSync(null, 1_000), "尚未同步");
  assert.equal(describeLastSync(1_000, 2_000), "刚刚同步");
  assert.equal(describeLastSync(1_000, 31_000), "30 秒前同步");
  assert.equal(describeLastSync(1_000, 121_000), "2 分钟前同步");
  assert.equal(describeLastSync(1_000, 2_000 + 3_600_000), "1 小时前同步");
});

test("时钟回拨不写出「-3 秒前」", () => {
  assert.equal(describeLastSync(10_000, 7_000), "刚刚同步");
});

test("页面承诺里必须同时有「不轮询」「不推送」「关闭后无后台」「草稿不自动发出」", () => {
  const text = PULL_PROMISES.map((promise) => promise.text).join("\n");
  assert.match(text, /没有轮询/);
  assert.match(text, /没有推送/);
  assert.match(text, /关闭或切走/);
  assert.match(text, /不会自动发出/);
  assert.match(text, /不会自动批准/);
});

test("代码里没有任何后台通道：没有定时器、没有推送、没有 Service Worker", () => {
  // 静态扫描，不是行为断言：这些 API 一旦出现，「拉模式」就不再成立，
  // 而单元测试跑不出「页面关掉后浏览器还在发请求」这种事。
  const dir = resolve("src");
  const forbidden = [
    /\bsetInterval\s*\(/,
    /\bEventSource\b/,
    /\bnew\s+WebSocket\b/,
    /navigator\.serviceWorker/,
    /serviceWorker\.register/,
  ];
  const offenders: string[] = [];
  for (const name of readdirSync(dir)) {
    if (!name.endsWith(".ts") || name.endsWith(".test.ts")) {
      continue;
    }
    const source = readFileSync(join(dir, name), "utf8");
    for (const pattern of forbidden) {
      if (pattern.test(source)) {
        offenders.push(`${name} 命中 ${pattern}`);
      }
    }
  }
  assert.deepEqual(offenders, [], `出现后台通道：${offenders.join("；")}`);
});

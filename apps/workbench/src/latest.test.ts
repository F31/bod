import test from "node:test";
import assert from "node:assert/strict";

import { createLatest } from "./latest.js";

/** 手动掌控落回时机的 promise：模拟「慢请求后到」。 */
function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (error: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  return { promise, resolve, reject };
}

/** 让出若干轮微任务，确保已经 resolve 的 await 链跑完。 */
async function settle(): Promise<void> {
  for (let i = 0; i < 4; i += 1) {
    await Promise.resolve();
  }
}

test("先发的慢请求后到时不覆盖后发的快请求", async () => {
  const latest = createLatest();
  const slow = deferred<string>();
  const fast = deferred<string>();

  const first = latest.run(() => slow.promise);
  const second = latest.run(() => fast.promise);

  // 用户已经切到 project-b：b 先回来并被采纳。
  fast.resolve("project-b");
  assert.deepEqual(await second, { state: "fresh", value: "project-b" });

  // project-a 的响应随后才到：它是过期的那一个。
  slow.resolve("project-a");
  assert.deepEqual(await first, { state: "stale" });
});

test("过期的失败不写成错误", async () => {
  const latest = createLatest();
  const slow = deferred<string>();
  const fast = deferred<string>();

  const first = latest.run(() => slow.promise);
  const second = latest.run(() => fast.promise);

  fast.resolve("project-b");
  await second;

  // 上一个项目的请求失败了，但那已经不是「现在」的事。
  slow.reject(new Error("request superseded"));
  assert.deepEqual(await first, { state: "stale" });
});

test("顺序完成时每次都被采纳，不误杀", async () => {
  const latest = createLatest();
  const first = await latest.run(async () => "a");
  const second = await latest.run(async () => "b");
  assert.deepEqual(first, { state: "fresh", value: "a" });
  assert.deepEqual(second, { state: "fresh", value: "b" });
});

test("cancel 作废在途请求，但之后新发的仍被采纳", async () => {
  const latest = createLatest();
  const inflight = deferred<string>();
  const pending = latest.run(() => inflight.promise);

  latest.cancel();
  inflight.resolve("late");
  assert.deepEqual(await pending, { state: "stale" }, "卸载后在途响应不得落回");

  // 取消不能被实现成一次性开关：后来发的请求必须照常生效。
  const after = await latest.run(async () => "next");
  assert.deepEqual(after, { state: "fresh", value: "next" });
});

test("当前这次真的失败时如实上报", async () => {
  const latest = createLatest();
  const failure = new Error("boom");
  const outcome = await latest.run(async () => {
    throw failure;
  });
  assert.equal(outcome.state, "failed");
  assert.equal(outcome.state === "failed" ? outcome.error : null, failure);
});

test("并发三次只认最后一次", async () => {
  const latest = createLatest();
  const gates = [deferred<number>(), deferred<number>(), deferred<number>()];
  const runs = gates.map((gate) => latest.run(() => gate.promise));

  // 落回顺序刻意反过来：3 → 1 → 2。
  gates[2]?.resolve(3);
  await settle();
  gates[0]?.resolve(1);
  await settle();
  gates[1]?.resolve(2);
  await settle();

  const outcomes = await Promise.all(runs);
  assert.deepEqual(
    outcomes.map((outcome) => outcome.state),
    ["stale", "stale", "fresh"],
  );
  assert.deepEqual(outcomes[2], { state: "fresh", value: 3 });
});

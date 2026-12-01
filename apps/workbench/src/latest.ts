/**
 * 「只认最后一次请求」。
 *
 * 抽成一处而不是三个屏幕各写一遍：过期响应的判据只有一条——**发出顺序与落回顺序
 * 不一致时，早发的那次必须在落地前被判定为作废**。三个组件各写一遍，就会出现
 * 三种略有差别的实现（有的忘了比错误分支、有的比错了序号），而差别只在竞态下暴露。
 *
 * 为什么必须有：屏幕 3.2/3.3 的项目过滤是「输入框 → 点刷新」，用户完全可能
 * 先查 project-a（慢），再改成 project-b（快）。b 先回来、a 后回来，若 a 照写，
 * 界面就变成「过滤框写着 b、列表是 a 的数据」——比报错更糟，因为它看起来是对的。
 *
 * 三种结局里 `stale` 是关键：调用方**什么都不许写**，连 `loading` 也不许改，
 * 更不许把过期的失败写成一条错误。作废的请求没有结论。
 */

/** 一次请求的结局。`stale` 不是失败，是「这次请求已经不关现在的事了」。 */
export type Latest<T> =
  | { state: "fresh"; value: T }
  | { state: "failed"; error: unknown }
  | { state: "stale" };

export interface LatestRunner {
  /** 发一次请求。返回 `stale` 时调用方必须丢弃结果（含错误）。 */
  run<T>(task: () => Promise<T>): Promise<Latest<T>>;
  /** 作废所有在途请求（组件卸载时用）：此后它们落回都算 `stale`。 */
  cancel(): void;
}

export function createLatest(): LatestRunner {
  let issued = 0;
  return {
    async run<T>(task: () => Promise<T>): Promise<Latest<T>> {
      // 取号在调用 `task` 之前：即使请求同步抛错，这一号也已经占住，
      // 不会有「后发的请求拿到更小的号」这种颠倒。
      const ticket = ++issued;
      try {
        const value = await task();
        return ticket === issued ? { state: "fresh", value } : { state: "stale" };
      } catch (error) {
        // 过期的失败同样丢弃：界面不该显示一条属于上一个项目的错误。
        return ticket === issued ? { state: "failed", error } : { state: "stale" };
      }
    },
    cancel() {
      // 推高一号，让所有在途请求的号都落后。不用布尔开关：
      // 开关复位时会把「取消之后新发的请求」一起误杀。
      issued += 1;
    },
  };
}

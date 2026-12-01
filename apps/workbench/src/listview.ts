/**
 * 列表加载的决策层：三态分流 + 「当前视图」提交 + 选择作废。
 *
 * 抽出来的理由不是「组件里不该有 if」，而是这三件事必须**在同一处**决定：
 * 丢弃（stale）、报错（failed）、提交（fresh）互斥；且「提交」还要连带回答
 * 「选中项还在不在」「是不是换了项目」。三个屏幕各写一遍，差别只在竞态和边界上暴露
 * ——那正是没有测试会碰到的地方。
 *
 * 组件剩下的是机械赋值：判断在这里，画法在 `.vue`。
 *
 * 三条不能让步的语义：
 * 1. `stale` 时**什么都不写**。不是「写一份旧的」，是连 `loading` 都不动。
 * 2. `failed` 时只写错误，**不动数据**。「当前视图」也不跟着输入框变：列表还是上一份。
 * 3. `committedProject` 描述的是**数据**，不是意图：只有数据落回后才等于输入框的值。
 */

import type { Latest } from "./latest.js";

/** 一次加载在界面上落成的三种结局。 */
export type LoadOutcome = "fresh" | "failed" | "stale";

/** 列表响应的最小形状（`DecisionList` / `DeliverableList` 都满足）。 */
export interface Page<T> {
  items: T[];
  total: number;
}

/** 一次「提交」要写进界面的全部内容。 */
export interface ListCommit<T> {
  /** 提交后「当前视图」所指的项目。 */
  committedProject: string;
  items: T[];
  total: number;
  /** 与上一次视图不是同一个项目：选择与详情都要作废。 */
  projectChanged: boolean;
  /** 原来选中的那一项不在新列表里（撤销权限、被过滤掉都算）。 */
  selectionGone: boolean;
}

/**
 * 决策结果。`write` 是**要不要动界面**，而不是「要不要重画」：
 * `none` 表示这次请求已经不关现在的事，调用方必须原样返回、不做任何赋值。
 */
export type ListDecision<T> =
  | { write: "none"; outcome: "stale" }
  | { write: "error"; outcome: "failed"; error: unknown }
  | { write: "all"; outcome: "fresh"; commit: ListCommit<T> };

export interface ListLoadArgs<T> {
  outcome: Latest<Page<T>>;
  /** 输入框在这次刷新里要去的项目。 */
  next: string;
  /** 界面当前视图所属的项目（上一次提交的结果）。 */
  committed: string;
  /** 当前选中项的标识；没有选中时传 `null`。 */
  selection: string | null;
  /** 从一行里取标识：3.2 取 `id`，3.3 取 `tracking_id`。 */
  idOf: (item: T) => string;
}

export function decideListLoad<T>(args: ListLoadArgs<T>): ListDecision<T> {
  const { outcome, next, committed, selection, idOf } = args;

  if (outcome.state === "stale") {
    return { write: "none", outcome: "stale" };
  }
  if (outcome.state === "failed") {
    return { write: "error", outcome: "failed", error: outcome.error };
  }

  const items = outcome.value.items;
  return {
    write: "all",
    outcome: "fresh",
    commit: {
      committedProject: next,
      items,
      total: outcome.value.total,
      projectChanged: next !== committed,
      // 没选中时不能报「选中项没了」：那会让刷新顺手清掉用户正在看的东西。
      selectionGone:
        selection !== null && !items.some((item) => idOf(item) === selection),
    },
  };
}

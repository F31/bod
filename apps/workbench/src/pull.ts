/**
 * 拉模式队列的纯逻辑：什么时候该同步、同步前后差了什么、以及这个页面**不承诺**什么。
 *
 * 背景：这一屏没有轮询、没有推送、没有 Service Worker。列表只在三种时刻更新——
 * 用户点刷新、切换项目（组件重建）、以及**页面从后台回到前台**。把这三件事写在一处，
 * 是因为「回前台同步」很容易被写成「每次 visibilitychange 都同步」：切走时也会触发
 * 一次事件，那样等于在用户看不见的时候发请求，正好违反「关闭/切走后不假装还在盯着」。
 *
 * 另一条必须写在最前面的现实：同步只能**问宿主要当前授权下的列表**，不能拿旧列表
 * 自行过滤。撤权、改项目成员、新待决都发生在宿主侧，前端唯一的正确动作是重新请求。
 */

/** 页面的可见性，取值与 `document.visibilityState` 对齐。 */
export type Visibility = "visible" | "hidden";

/** 回前台要不要重新拉一次列表。 */
export type ResyncPlan = "reload" | "none";

/**
 * 只有在**从后台回到前台**时才同步。
 *
 * 三条对照：
 * - `hidden → visible`：`reload`。用户在别处待了一会儿，队列可能已经变了。
 * - `visible → visible`：`none`。不是回前台（浏览器偶发重复事件，或窗口获得焦点但一直可见）。
 * - `visible → hidden`：`none`。切走时发请求等于「在用户看不见时替他把数据取回来」，
 *   既没用，也让「关闭页面后没有后台触达」这句承诺变得可疑。
 */
export function planResync(previous: Visibility, next: Visibility): ResyncPlan {
  return previous === "hidden" && next === "visible" ? "reload" : "none";
}

/** 把 `document.visibilityState` 收窄成两态：`prerender` 之类的中间态按不可见处理。 */
export function toVisibility(raw: string): Visibility {
  return raw === "visible" ? "visible" : "hidden";
}

/** 同步结果的一句话：说清「变了什么」，而不是只说「已刷新」。 */
export interface SyncDiff {
  /** 新出现的条目（不在上一份列表里）。 */
  readonly added: readonly string[];
  /** 同一标识但内容变了：这是「更新同一条」，不是「多了一条」。 */
  readonly updated: readonly string[];
  /** 上一份有、这一份没有（撤权、已解决、被过滤）。 */
  readonly removed: readonly string[];
  /** 两次都一模一样。 */
  readonly unchanged: number;
}

/**
 * 比较两份列表。
 *
 * `signature` 决定「变了没有」：只比引用没有意义（每次响应都是新对象，全会算「变了」），
 * 只比标识又永远算「没变」。调用方给一个稳定的内容签名（如 `JSON.stringify` 或
 * 「修订号 + 摘要」），这里只做集合运算。
 *
 * 判据「重复事件更新同一待决」在宿主侧由投影的幂等标识保证（`coverage:{跟踪项}:{目标}`
 * 之类）。这一层只负责把它**说清楚**：同标识出现一次、内容变化记进 `updated`。
 */
export function diffRows<T>(
  before: readonly T[],
  after: readonly T[],
  idOf: (item: T) => string,
  signature: (item: T) => string,
): SyncDiff {
  const previous = new Map<string, string>();
  for (const item of before) {
    previous.set(idOf(item), signature(item));
  }
  const added: string[] = [];
  const updated: string[] = [];
  let unchanged = 0;
  const seen = new Set<string>();
  for (const item of after) {
    const id = idOf(item);
    // 同一份响应里重复出现同一个标识：只算一次，界面上不该出现两行同一条。
    if (seen.has(id)) {
      continue;
    }
    seen.add(id);
    const prior = previous.get(id);
    if (prior === undefined) {
      added.push(id);
    } else if (prior !== signature(item)) {
      updated.push(id);
    } else {
      unchanged += 1;
    }
  }
  const removed: string[] = [];
  for (const id of previous.keys()) {
    if (!seen.has(id)) {
      removed.push(id);
    }
  }
  return { added, updated, removed, unchanged };
}

/** 同步报告：没有变化时也要说「没有变化」，别让用户以为按钮没生效。 */
export function describeSync(diff: SyncDiff): string {
  if (diff.added.length === 0 && diff.updated.length === 0 && diff.removed.length === 0) {
    return `已同步：${diff.unchanged} 条均无变化`;
  }
  const parts: string[] = [];
  if (diff.added.length > 0) parts.push(`新增 ${diff.added.length} 条`);
  if (diff.updated.length > 0) parts.push(`更新 ${diff.updated.length} 条`);
  if (diff.removed.length > 0) parts.push(`移出 ${diff.removed.length} 条`);
  return `已同步：${parts.join("、")}（未变 ${diff.unchanged} 条）`;
}

/**
 * 「移出」不等于「已解决」。
 *
 * 列表是按当前授权投影的，一条待决从列表里消失可能是被别人处理了、也可能是自己被
 * 撤了权。界面不能替宿主下结论，所以这条文案只说发生了什么。
 */
export const REMOVED_NOTE = "「移出」只表示本次授权下不再可见，不表示已解决或已关闭";

/** 这个页面做了什么、不做什么。要显示给用户，不能只写在代码注释里。 */
export interface PullPromise {
  readonly code: string;
  readonly text: string;
}

export const PULL_PROMISES: readonly PullPromise[] = [
  {
    code: "pull-only",
    text: "拉模式：列表只在打开、点刷新、回到本页时同步；没有轮询",
  },
  {
    code: "no-push",
    text: "前台没有推送通道：宿主不会主动往这个页面推事件",
  },
  {
    code: "no-background",
    text: "关闭或切走本页后没有后台触达：不会有通知、不会有后台同步",
  },
  {
    code: "draft-not-sent",
    text: "草稿只表示「已保存」：不会自动发出，也不会自动批准",
  },
];

/** 最后同步时刻的读法。从未同步过与「刚刚」必须分开说。 */
export function describeLastSync(lastSyncedAt: number | null, now: number): string {
  if (lastSyncedAt === null) {
    return "尚未同步";
  }
  const seconds = Math.max(0, Math.round((now - lastSyncedAt) / 1000));
  if (seconds < 5) {
    return "刚刚同步";
  }
  if (seconds < 60) {
    return `${seconds} 秒前同步`;
  }
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) {
    return `${minutes} 分钟前同步`;
  }
  return `${Math.floor(minutes / 60)} 小时前同步`;
}

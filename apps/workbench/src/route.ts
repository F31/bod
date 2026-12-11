/**
 * 限域链接路由：URL 只表达「去哪个入口、看哪个项目、选中哪一条」。
 *
 * 三条边界写在这里，而不是散进 `App.vue`：
 *
 * 1. **链接不是授权凭证。** `project` 只会被拼成 `?project_id=`，可见性由宿主按当前
 *    主体判定。解析器因此**不校验、不点赞**：它分不出「项目不存在」与「项目存在但你没
 *    权限」，也刻意不去分——界面一旦能区分这两件事，就等于泄露了后者的存在。
 * 2. **不认识的链接要说出来。** 未知入口回落默认页并给出提示；静默回落会让人以为
 *    「我分享的那一页就是这个」。
 * 3. **切换上下文必须整体重装。** 项目一变，在途响应即便字段对得上也不可信——它可能是
 *    按旧项目筛出来的。`planRoute` 把「要不要作废在途」算成返回值，组件照着执行。
 *
 * 不依赖 `location`：解析接收字符串、写入交给调用方，于是 `node --test` 能直接覆盖。
 */

/** 一级入口。顺序即界面上的顺序。 */
export const ENTRIES = ["assign", "decisions", "deliverables", "nodes", "settings"] as const;
export type Entry = (typeof ENTRIES)[number];

export const DEFAULT_ENTRY: Entry = "assign";

/**
 * 入口标签的单一来源：`App.vue` 的一级入口条从这里生成，提示文案也从这里取词。
 * 两处各写一份，改一处就会有一句文案说错页面。
 */
export const ENTRY_LABELS: Record<Entry, string> = {
  assign: "交办",
  decisions: "待我决定",
  deliverables: "交付物",
  nodes: "执行节点",
  settings: "数据与连接",
};

/**
 * 支持「选中某一条」的入口。交办页没有「某一条」，设置页没有业务对象；
 * 给它们留 `target` 会造出「链接说定向了、界面其实没选」的假一致。
 */
const TARGETABLE: readonly Entry[] = ["decisions", "deliverables"];

export interface HashRoute {
  entry: Entry;
  /** 空串表示「不限项目」。只用空串，不用 `undefined`：界面里只有一种「没有值」。 */
  project: string;
  /** 空串表示「不定向选中」。 */
  target: string;
}

export type RouteNoticeCode =
  | "unknown-entry"
  | "target-unsupported"
  | "ignored-param";

export interface RouteNotice {
  code: RouteNoticeCode;
  /** 直接展示给人看的一句话。 */
  text: string;
}

export interface ParsedRoute {
  route: HashRoute;
  notices: RouteNotice[];
}

export function isEntry(value: string): value is Entry {
  return (ENTRIES as readonly string[]).includes(value);
}

export function isTargetable(entry: Entry): boolean {
  return TARGETABLE.includes(entry);
}

/** 只认识这两个查询参数；其余一律提示「不影响本页」，而不是悄悄照单全收。 */
const KNOWN_PARAMS = new Set(["project", "target"]);

/**
 * 解析 `location.hash`（也接受不带 `#` 的写法，便于测试与内联链接）。
 *
 * 永远返回一个可用路由：坏链接回落默认入口 + 一条 notice。界面必须把 notice 显示出来，
 * 否则「回落」就等于「假装正常」。
 */
export function parseHash(raw: string): ParsedRoute {
  const notices: RouteNotice[] = [];
  const trimmed = raw.trim().replace(/^#/, "");
  const [pathPart = "", queryPart = ""] = trimmed.split("?", 2);
  const path = pathPart.replace(/^\/+/, "").replace(/\/+$/, "");

  let entry: Entry = DEFAULT_ENTRY;
  if (path.length === 0) {
    // 空 hash 是「刚打开」，不是坏链接：不提示，也不假装用户点了什么。
  } else if (isEntry(path)) {
    entry = path;
  } else {
    notices.push({
      code: "unknown-entry",
      text: `链接里的入口「${path}」不在本切片，已回到「${ENTRY_LABELS[DEFAULT_ENTRY]}」`,
    });
  }

  const params = new URLSearchParams(queryPart);
  const project = (params.get("project") ?? "").trim();
  let target = (params.get("target") ?? "").trim();
  if (target.length > 0 && !isTargetable(entry)) {
    notices.push({
      code: "target-unsupported",
      text: `「${ENTRY_LABELS[entry]}」没有可定向的条目，链接里的 target 已忽略`,
    });
    target = "";
  }

  // 参数名去重后报告：同一条链接里重复写三次 `utm_source` 只是一句提示，不是三条。
  const unknown = [...new Set([...params.keys()].filter((key) => !KNOWN_PARAMS.has(key)))];
  if (unknown.length > 0) {
    notices.push({
      code: "ignored-param",
      text: `链接里的 ${unknown.join("、")} 不影响本页：本页只按项目与条目定位`,
    });
  }

  return { route: { entry, project, target }, notices };
}

/** 序列化。`target` 只在可定向入口写出——写出来就一定选得上，不写就不暗示。 */
export function formatHash(route: HashRoute): string {
  const params: string[] = [];
  const project = route.project.trim();
  const target = route.target.trim();
  if (project.length > 0) {
    params.push(`project=${encodeURIComponent(project)}`);
  }
  if (target.length > 0 && isTargetable(route.entry)) {
    params.push(`target=${encodeURIComponent(target)}`);
  }
  const query = params.length > 0 ? `?${params.join("&")}` : "";
  return `#/${route.entry}${query}`;
}

export function sameRoute(a: HashRoute, b: HashRoute): boolean {
  return (
    a.entry === b.entry &&
    a.project.trim() === b.project.trim() &&
    a.target.trim() === b.target.trim()
  );
}

/**
 * 列表请求的查询串。
 *
 * 只有这两屏按项目过滤：交办页是表单（项目由表单自己填），设置页没有项目维度。
 * 重要的是这里**只产出 `project_id`**——链接带来的值没有第二条路可以进请求，
 * 也就没有「顺手把它当授权凭据」的机会。
 */
export function listQuery(route: HashRoute): string {
  if (route.entry !== "decisions" && route.entry !== "deliverables") {
    return "";
  }
  const project = route.project.trim();
  return project.length > 0 ? `?project_id=${encodeURIComponent(project)}` : "";
}

export interface RoutePlan {
  entryChanged: boolean;
  projectChanged: boolean;
  targetChanged: boolean;
  /** 上下文整体重装：在途响应一律作废（`latest.cancel()`），组件整块重建。 */
  remount: boolean;
  /** 选中项必须清掉：它属于上一个上下文。 */
  dropSelection: boolean;
}

/**
 * 两次路由之间要做什么。
 *
 * `remount` 与 `dropSelection` 分开，是因为它们不等价：只换 target 不需要重建组件
 * （列表没变，省一次请求），但旧选中一定要换；换项目则两者都要。
 */
export function planRoute(prev: HashRoute, next: HashRoute): RoutePlan {
  const entryChanged = prev.entry !== next.entry;
  const projectChanged = prev.project.trim() !== next.project.trim();
  const targetChanged = prev.target.trim() !== next.target.trim();
  const remount = entryChanged || projectChanged;
  return {
    entryChanged,
    projectChanged,
    targetChanged,
    remount,
    dropSelection: remount || targetChanged,
  };
}

export type Located<T> =
  | { kind: "hit"; item: T }
  | { kind: "miss"; text: string }
  | { kind: "none" };

/**
 * 按链接定位选中项——**只在已经取回的可见列表里找**。
 *
 * 找不到就如实说「不在当前可见列表」，绝不为它单独发一次 GET：那一次请求会回答
 * 「这个 id 存在吗」，而这个问题本身就是越权信息的出口。列表是宿主按当前授权筛过的，
 * 「不在列表里」只能等于「按当前授权看不到」，不能推出别的。
 */
export function locateTarget<T>(
  items: readonly T[],
  target: string,
  idOf: (item: T) => string,
  entry: Entry,
): Located<T> {
  const want = target.trim();
  if (want.length === 0 || !isTargetable(entry)) {
    return { kind: "none" };
  }
  const hit = items.find((item) => idOf(item) === want);
  if (hit) {
    return { kind: "hit", item: hit };
  }
  return {
    kind: "miss",
    text: `链接指向的条目 ${want} 不在当前可见列表里：可能未获授权、已被处理，或项目过滤不符。本页不会为它单独查询。`,
  };
}

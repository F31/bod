/**
 * 待决卡的读法：动词首行 + 三个元信息 + 五段展开。
 *
 * 这一层只做「把宿主给的事实排成一句话」，不新增断言。凡是宿主没给的
 * （证据修订、待决到期时间），一律输出 `unknown: true` 的**未知**行——
 * 界面上「没显示」与「显示成正常」是两件完全不同的事，后者会把缺失当成结论。
 *
 * 证明范围不是「列表没给」：宿主在时间线每一格都给了 `scope`（这一格能证明什么、
 * 不能证明什么）。所以证据段取**最后一条 `confirmed` 节点**的范围来读，而不是报未知；
 * 只有时间线里一格都没证实、或那一格的范围是空串时，才写未知。
 * 取最后一条而非「第一条有范围的」：更早那一格的范围描述的是更早那一步，
 * 拿它当当前范围等于把旧结论读成新结论。
 *
 * 动词不是界面编的：能提交就把宿主放行的第一个动作名当前缀（`observe` → 「补证观察」），
 * 不能提交但动作码还在，就用第一个动作码的名字；一个动作都没有，才退回按类别写的
 * 等待语（「等待回复」「等待对账」）。这样首行永远不会承诺一个宿主不受理的动作。
 */

import type { DecisionItem, TimelineNode } from "./generated/api.js";
import {
  dispositionLabel,
  readDisposition,
  splitManual,
  visibleActions,
} from "./disposition.js";
import type { Disposition } from "./disposition.js";
import { actionOptions, decisionRow, ownerLabel } from "./screen32.js";
import type { ActionOption } from "./screen32.js";

/** 一段展开里的一行。`unknown` 为真表示这一行是「不知道」，不是结论。 */
export interface CardLine {
  readonly text: string;
  readonly unknown: boolean;
  /** 时间线节点专用：稳定标识与状态，供 DOM 断言按格读取。 */
  readonly nodeId?: string;
  readonly nodeState?: string;
}

export type CardSectionKey =
  | "disposition"
  | "evidence"
  | "validity"
  | "options"
  | "authority"
  | "meanwhile"
  | "timeline";

export interface CardSection {
  readonly key: CardSectionKey;
  readonly title: string;
  readonly lines: readonly CardLine[];
}

export interface CardMeta {
  readonly label: string;
  readonly text: string;
  readonly unknown: boolean;
}

/** 一张待决卡的全部文案。组件只照着画，不再做判断。 */
export interface DecisionCardView {
  readonly id: string;
  readonly kind: string;
  /** 处置类别标签；未知时是「处置类别未知」，不是空白。 */
  readonly disposition: string;
  /** 对账处置为真：界面不给重发入口，提交闸门也会挡。 */
  readonly blocksResend: boolean;
  readonly verb: string;
  readonly object: string;
  readonly firstLine: string;
  readonly meta: readonly CardMeta[];
  readonly canAct: boolean;
  /** 只读用户看到的等待原因；能动手时为 `null`。 */
  readonly readOnlyNote: string | null;
  /** 五节点的一句话结论，宿主算好；只读端的「已答复，接续待确认」落在这里。 */
  readonly timelineHeadline: string;
  readonly sections: readonly CardSection[];
}

/** 一个动作都没有时的等待语。按类别给，不按人名猜。 */
const WAITING_VERBS: Record<string, string> = {
  coverage: "等待补证",
  "send-blocked": "等待重审",
  "send-unknown": "等待对账",
  question: "等待答复",
  case: "等待对账",
};

const KIND_LABELS: Record<string, string> = {
  coverage: "覆盖待核实",
  "send-blocked": "发送被拦",
  "send-unknown": "回执未知",
  question: "待澄清",
  case: "对账案件",
};

function kindLabel(kind: string): string {
  return KIND_LABELS[kind] ?? kind;
}

/**
 * 这一条此刻真正摆在人面前的动作。
 *
 * 先过处置：对账处置下 `send` 要从集合里消失，否则「隐藏直接重发」就只是一句话，
 * 按钮还在原地等人点。
 */
function visibleOptions(item: DecisionItem): readonly ActionOption[] {
  return visibleActions(readDisposition(item.disposition), actionOptions(item));
}

function visibleSubmittable(item: DecisionItem): readonly ActionOption[] {
  return visibleOptions(item).filter((option) => option.here);
}

/**
 * 首行的动词。
 *
 * 优先级：能在本屏提交的动作 > 宿主列出的第一个动作码 > 按类别的等待语。
 * 第一优先是唯一一种「点了真的会受理」的动作，所以它才配做首行动词。
 */
export function cardVerb(item: DecisionItem): string {
  const submittable = visibleSubmittable(item).at(0);
  if (submittable) {
    return submittable.label;
  }
  const first = visibleOptions(item).at(0);
  if (first) {
    return first.label;
  }
  return WAITING_VERBS[item.kind] ?? "等待处理";
}

/** 首行的对象：客户/环境，没有目标时退回宿主给的标识（比编一个空目标诚实）。 */
export function cardObject(item: DecisionItem): string {
  const row = decisionRow(item);
  const trimmed = row.target.trim();
  return trimmed === "" ? "（对象未知）" : trimmed;
}

/** 默认动作：能提交的里面取第一个，否则取宿主列出的第一个，都没有就是 `null`。 */
export function defaultAction(item: DecisionItem): ActionOption | null {
  return visibleSubmittable(item).at(0) ?? visibleOptions(item).at(0) ?? null;
}

/**
 * 处置段：这一条「怎么处理」。
 *
 * 排在证据之前，因为它是用户的第一个问题（「这要我做什么吗」），证据是追问。
 * 四类各按规格给允许的下一步；宿主没给的类别就说未知，不拿 `kind` 顶替。
 */
function dispositionSection(
  item: DecisionItem,
  disposition: Disposition | null,
): CardSection {
  if (disposition === null) {
    return {
      key: "disposition",
      title: "怎么处理",
      lines: [
        {
          text: "处置类别未知（宿主未给出，或给的是界面不认识的码）；界面不按待决类型反推，请按「所需决定」处理",
          unknown: true,
        },
      ],
    };
  }
  switch (disposition) {
    case "auto-decided":
      return {
        key: "disposition",
        title: "怎么处理：自动决定",
        lines: [
          { text: "宿主已按策略自动裁定，不需要你在本屏决定", unknown: false },
          {
            text: "适用的策略与裁定结果未知（列表未给出；需到目标详情核对依据）",
            unknown: true,
          },
        ],
      };
    case "auto-evidence":
      return {
        key: "disposition",
        title: "怎么处理：自动补证",
        lines: [
          { text: "宿主已自动核对来源，你只需确认来源是否可用", unknown: false },
          {
            text: "核对来源与更新时间未知（列表未给出；受限来源不展示名称、地址与时间）",
            unknown: true,
          },
        ],
      };
    case "manual": {
      const split = splitManual(visibleOptions(item));
      return {
        key: "disposition",
        title: "怎么处理：人工裁定（分列）",
        lines: split.map((part) => ({
          text:
            part.actions.length === 0
              ? `${part.title}：这一条不需要`
              : `${part.title}：${part.actions
                  .map(
                    (option) =>
                      `${option.label}（${option.here ? "本屏可提交" : "在交办页"}）`,
                  )
                  .join(" / ")}`,
          unknown: false,
        })),
      };
    }
    case "reconcile":
      return {
        key: "disposition",
        title: "怎么处理：待决对账",
        lines: [
          {
            text: "发送后失联，结果待核对：这既不代表没发出去，也不代表已送达",
            unknown: false,
          },
          {
            text: "界面不提供直接重发：结果未明时重发就是第二次外发",
            unknown: false,
          },
          {
            text: "可以做的：按条目标识查证、提交具名证据、或移交给能查证的人",
            unknown: false,
          },
        ],
      };
  }
}

/**
 * 证明范围：取时间线里**最后一条已证实**节点的 `scope`。
 *
 * 不往前回落——更早那一格的范围说的是更早那一步，拿它当当前范围就是把旧结论
 * 读成新结论。`terminated` 不算已证实（它说的是「不再往下走」）。
 * 一格都没证实时返回 `null`，由调用方写未知。
 */
export function proofScope(
  nodes: readonly TimelineNode[] | undefined,
): { title: string; scope: string } | null {
  const list = nodes ?? [];
  for (let index = list.length - 1; index >= 0; index -= 1) {
    const node = list[index];
    if (node === undefined || String(node.state ?? "") !== "confirmed") {
      continue;
    }
    return {
      title: node.title ?? "",
      scope: (node.scope ?? "").trim(),
    };
  }
  return null;
}

/**
 * 上下文引用（P2 任务 3.1 前置）：这条待决引自哪条决定 / 哪份委任 / 哪个会话 /
 * 哪条源事件 / 哪个里程碑。
 *
 * 三态必须分开说，不能都写成「未知」：
 * - `absent`：宿主查过，这条没有登记——这是**已知事实**，不是不知道；
 * - `present`：登记了，逐项列出有值的那些（空项不占位，免得读者以为「给了空值」）；
 * - `unsupported`：登记了但版本读不懂——这一条必须报「已降级」，
 *   因为新版本可能带着本版本不理解的约束，把它当普通记录用等于让约束静默消失。
 *
 * 这一版**不参与判定**：这些引用只回答「引自哪儿」，不改变动作、处置与结论。
 */
function contextRefsLine(item: DecisionItem): CardLine {
  const view = item.context_refs as
    | { state?: string; schema_version?: number | null; decision_ref?: string | null;
        mandate_ref?: string | null; session_ref?: string | null;
        source_event_id?: string | null; milestone?: string | null }
    | undefined;
  if (view === undefined || view === null) {
    // 旧宿主不带这个键：未知，不是「没有」。
    return { text: "上下文引用未知（宿主未给）", unknown: true };
  }
  if (view.state === "unsupported") {
    const version = view.schema_version ?? "未知";
    return {
      text: `上下文引用版本 ${version} 本版本读不懂：这一条已降级，不按普通记录处理`,
      unknown: true,
    };
  }
  if (view.state === "absent") {
    return {
      text: "上下文引用：未登记（宿主查过，这条没有）",
      unknown: false,
    };
  }
  if (view.state !== "present") {
    // 宿主给了界面不认识的态：不猜，也不当成「没有」。
    return {
      text: `上下文引用状态未知（宿主给了界面不认识的码：${String(view.state)}）`,
      unknown: true,
    };
  }
  const parts: string[] = [];
  if (view.decision_ref) parts.push(`决定 ${view.decision_ref}`);
  if (view.mandate_ref) parts.push(`委任 ${view.mandate_ref}`);
  if (view.session_ref) parts.push(`会话 ${view.session_ref}`);
  if (view.source_event_id) parts.push(`源事件 ${view.source_event_id}`);
  if (view.milestone) parts.push(`里程碑 ${view.milestone}`);
  if (parts.length === 0) {
    // 库里拒写全空，但将来别的写入方可能写出这种记录：如实说，不编造。
    return { text: "上下文引用：登记了但五项都为空", unknown: true };
  }
  return { text: `上下文引用：${parts.join(" · ")}`, unknown: false };
}

function evidenceSection(item: DecisionItem): CardSection {
  const summary = item.summary.trim();
  const revision = (item.revision ?? "").trim();
  const proof = proofScope(item.timeline);
  const proofLine: CardLine =
    proof === null
      ? { text: "证明范围未知（时间线里没有已证实的节点）", unknown: true }
      : proof.scope === ""
        ? { text: `证明范围未知（「${proof.title}」未给出范围）`, unknown: true }
        : {
            text: `证明范围（至「${proof.title}」）：${proof.scope}`,
            unknown: false,
          };
  return {
    key: "evidence",
    title: "证据",
    lines: [
      summary === ""
        ? { text: "阻塞摘要未知（宿主未给）", unknown: true }
        : { text: `阻塞摘要：${summary}`, unknown: false },
      revision === ""
        ? { text: "证据修订未知（宿主未给）", unknown: true }
        : { text: `证据修订：${revision}`, unknown: false },
      proofLine,
      contextRefsLine(item),
    ],
  };
}

function validitySection(): CardSection {
  // 待决到期时间在宿主侧没有事实源（`expires_at` 只属于管理委任与客户回执，
  // 待决是纯投影、无委任关联），所以这里只能说未知。不造一个「长期有效」。
  return {
    key: "validity",
    title: "有效期",
    lines: [
      {
        text: "有效期未知（宿主没有给出待决到期时间；本切片没有这条事实源）",
        unknown: true,
      },
    ],
  };
}

function optionsSection(item: DecisionItem): CardSection {
  const options = visibleOptions(item);
  const def = defaultAction(item);
  if (options.length === 0) {
    return {
      key: "options",
      title: "其他选项",
      lines: [{ text: "宿主没有列出可采取动作", unknown: true }],
    };
  }
  const rest = options.filter((option) => option.code !== def?.code);
  if (rest.length === 0) {
    return {
      key: "options",
      title: "其他选项",
      lines: [
        {
          text: `只有「${def?.label ?? options[0]?.label ?? ""}」这一项，没有其它可选动作`,
          unknown: false,
        },
      ],
    };
  }
  return {
    key: "options",
    title: "其他选项",
    lines: rest.map((option) => ({
      text: `${option.label}（${option.code}）· ${
        option.here ? "本屏可提交" : "不在本屏受理"
      }：${option.note}`,
      unknown: false,
    })),
  };
}

function authoritySection(item: DecisionItem): CardSection {
  const submittable = visibleSubmittable(item);
  const lines: CardLine[] = [
    {
      text: "动作列表由宿主按当前授权过滤后下发；界面不判定权限，也不自行放行",
      unknown: false,
    },
  ];
  if (submittable.length > 0) {
    lines.push({
      text: `本屏可提交：${submittable.map((option) => option.code).join(" / ")}`,
      unknown: false,
    });
  } else {
    lines.push({
      text: "本屏可提交：无（按当前授权只能看，不能在这里动手）",
      unknown: true,
    });
  }
  return { key: "authority", title: "授权来源", lines };
}

const TIMELINE_STATE_LABELS: Record<string, string> = {
  confirmed: "已确认",
  pending: "待确认",
  terminated: "已终止",
};

/**
 * 五节点时间线：只画宿主给的节点，不按 `kind` 推哪一格已经完成。
 *
 * `pending` / `terminated` 都标 `unknown = true`——它们说的是「不知道」和「不再往下走」，
 * 不是「成功」。时间与来源缺失时明写未知，不填当前时间冒充证据时间。
 */
function timelineSection(item: DecisionItem): CardSection {
  const nodes = item.timeline ?? [];
  if (nodes.length === 0) {
    return {
      key: "timeline",
      title: "进度时间线",
      lines: [
        {
          text: "时间线未知（宿主未给出节点；不按待决类型推测进度）",
          unknown: true,
        },
      ],
    };
  }
  return {
    key: "timeline",
    title: "进度时间线",
    lines: nodes.map((node) => {
      const state = String(node.state ?? "");
      const label = TIMELINE_STATE_LABELS[state] ?? "状态未知";
      const time = node.at?.trim() || "未知";
      const source = node.source?.trim() || "未知";
      const scope = node.scope?.trim() || "证明范围未知";
      return {
        text: `${node.title} · ${label}｜时间：${time}｜来源：${source}｜范围：${scope}｜${node.detail}`,
        unknown: state !== "confirmed",
        nodeId: node.id,
        nodeState: state,
      };
    }),
  };
}

function meanwhileSection(othersNeedMe: number): CardSection {
  const count = Math.max(0, Math.trunc(othersNeedMe));
  return {
    key: "meanwhile",
    title: "可继续的工作",
    lines: [
      {
        text:
          count === 0
            ? "本屏没有其它需要你动手的事项"
            : `本屏另有 ${count} 条需要你动手，与这条互不阻塞`,
        unknown: false,
      },
      {
        text: "这条的其它动作按「其他选项」写明的环节继续，不必等在这里",
        unknown: false,
      },
    ],
  };
}

export interface CardContext {
  /** 同一屏里除本条之外还能动手的条数。 */
  readonly othersNeedMe: number;
}

/** 一张卡。判断都在上面几个函数里，这里只做拼装。 */
export function decisionCard(item: DecisionItem, context: CardContext): DecisionCardView {
  const object = cardObject(item);
  const verb = cardVerb(item);
  const disposition = readDisposition(item.disposition);
  const canAct = visibleSubmittable(item).length > 0;
  const owner = ownerLabel(item.blocking_actor);
  // 影响目标只认客户/环境：`subject` 是条目标识（意图号、问题号），拿它冒充目标会
  // 让「影响谁」看起来有答案。首行的对象可以用 `subject`，那是「这条在说哪个东西」。
  const customer = (item.customer_id ?? "").trim();
  const environment = (item.environment ?? "").trim();
  const target = customer !== "" && environment !== "" ? `${customer}/${environment}` : null;
  const expected = item.expected_revision.trim();

  const meta: CardMeta[] = [
    { label: "等待者", text: owner, unknown: owner === "未指派" },
    {
      label: "影响目标",
      text: target ?? "未知（该条没有绑定客户/环境）",
      unknown: target === null,
    },
    {
      label: "提交修订",
      text: expected === "" ? "未知（该条没有可比对的修订）" : expected,
      unknown: expected === "",
    },
  ];

  return {
    id: item.id,
    kind: kindLabel(item.kind),
    disposition: dispositionLabel(disposition),
    blocksResend: disposition === "reconcile",
    verb,
    object,
    firstLine: `${verb} · ${object}`,
    meta,
    canAct,
    readOnlyNote: canAct
      ? null
      : `这条不在这里受理：等 ${owner} 处理；当前授权内没有可提交的动作（界面不判定权限，以宿主列表为准）。`,
    timelineHeadline:
      item.timeline_headline?.trim() || "时间线未知（宿主未给出结论）",
    sections: [
      dispositionSection(item, disposition),
      evidenceSection(item),
      validitySection(),
      optionsSection(item),
      authoritySection(item),
      meanwhileSection(context.othersNeedMe),
      timelineSection(item),
    ],
  };
}

export interface NeedSplit {
  /** 首屏：有在本屏可提交动作的条目。 */
  readonly needsMe: readonly DecisionItem[];
  /** 其余：不在本屏受理（等他人或在别的环节）。 */
  readonly waitingOnOthers: readonly DecisionItem[];
}

/**
 * 首屏只列「需要你动手」的条目。
 *
 * 判据不是「宿主有没有给你看」，而是「你有没有这里能提交的动作」——一个动作都没有的
 * 条目不是不需要处理，而是不需要**你在这里**处理。它们不消失，退到第二组并标出处理人，
 * 免得「首屏干净」被读成「没有风险」。
 */
export function splitByNeed(items: readonly DecisionItem[]): NeedSplit {
  const needsMe: DecisionItem[] = [];
  const waitingOnOthers: DecisionItem[] = [];
  for (const item of items) {
    // 用「过完处置的动作」判断：对账条目即使宿主列了 send，也不该进首屏——
    // 它此刻唯一该做的是查证，而查证不是本屏能提交的动作。
    if (visibleSubmittable(item).length > 0) {
      needsMe.push(item);
    } else {
      waitingOnOthers.push(item);
    }
  }
  return { needsMe, waitingOnOthers };
}

/** 两组各自的标题。数字由调用方给，避免这里再数一遍列表。 */
export function groupNotes(
  needsMeCount: number,
  waitingCount: number,
): { readonly primary: string; readonly secondary: string } {
  const primary =
    needsMeCount === 0
      ? "首屏没有需要你动手的待决"
      : `需要你动手（${needsMeCount} 条）`;
  const secondary =
    waitingCount === 0
      ? ""
      : `另有 ${waitingCount} 条不在本屏受理：等他人处理，或在别的环节继续`;
  return { primary, secondary };
}

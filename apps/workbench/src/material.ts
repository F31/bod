/**
 * 设置页的「材料处置」入口（切片 1 / 1.4 + 1.5）。
 *
 * 三条诚实边界：
 *
 * 1. **读取预览不写库。** 打开这一格只发 GET；三个动作都只是选项，直到人点确认。
 * 2. **不明保持不明。** 宿主给的 `unknown` / `uncontrolled` 原样呈现，不把它们
 *    归进「已清理」——「代码里没有副本」不是「确认没有副本」。
 * 3. **回执是当时写下的。** 执行后展示宿主回执；再点读回只会取同一份，不重算。
 *
 * 组件放在 .ts 里用 h() 渲染，和 settings.ts 同理由：node --test 能拿到真实 SSR
 * DOM 字符串，而不只是读模板源码猜页面画了什么。
 */
import { defineComponent, h, ref, type PropType } from "vue";

import type { HostClient } from "./api.js";
import type {
  ImpactItemView,
  MaterialDisposalPreviewView,
  MaterialReceiptView,
  ReceiptItemView,
} from "./generated/api.js";

/** 三个动作的稳定标识与文案。标识与宿主的 `DisposalAction.as_str()` 同一口径。 */
export const DISPOSAL_ACTIONS = [
  {
    id: "remove-reference",
    label: "从目标移除引用",
    hint: "只关这一个目标的预览 / 搜索 / 下载；共享访问与源材料不动",
  },
  {
    id: "revoke-access",
    label: "撤销共享访问",
    hint: "只撤这一名主体的共享读权；目标引用不动",
  },
  {
    id: "delete-material",
    label: "删除源材料",
    hint: "仅在无生效引用且保留期已过时执行；预览说能删不代表执行时能删",
  },
] as const;

export type DisposalActionId = (typeof DISPOSAL_ACTIONS)[number]["id"];

export interface ConsoleLine {
  readonly label: string;
  readonly value: string;
  /** 没有结论的行要标出来，不能混在结论行里。 */
  readonly inconclusive: boolean;
}

/** 影响项按宿主给的结论逐字呈现；`redacted` 只表示名称被裁掉，不表示没有这项。 */
export function impactLines(preview: MaterialDisposalPreviewView): ConsoleLine[] {
  return preview.items.map((item: ImpactItemView) => ({
    label: item.label,
    value:
      item.clearance === "unknown"
        ? `${item.clearance_label}（宿主未确认）${item.redacted ? "；名称按权限裁剪" : ""}`
        : `${item.clearance_label}${item.redacted ? "；名称按权限裁剪" : ""}：${item.detail}`,
    inconclusive: item.clearance === "unknown" || item.clearance === "uncontrolled",
  }));
}

/** 回执五态的逐项展示。数与条目一一对应，不用总数代替明细。 */
export function receiptLines(receipt: MaterialReceiptView): ConsoleLine[] {
  return receipt.items.map((item: ReceiptItemView) => ({
    label: item.label,
    value: `${item.state_label}${item.due_at_ms == null ? "" : `（到期 ${item.due_at_ms}）`}：${item.detail}`,
    inconclusive: item.state === "unconfirmed" || item.state === "irreversible",
  }));
}

/** 计数行：不明与无法控制单独列出，不并进「已清理」。 */
export function summaryLine(preview: MaterialDisposalPreviewView): string {
  return `已清理 ${preview.cleared} / 待到期 ${preview.pending} / 无法控制 ${preview.uncontrolled} / 不明 ${preview.unknown}`;
}

/** 确认按钮上的话必须说清动作与目标，不能只有一个「确定」。 */
export function confirmText(action: string, targetId: string): string {
  const found = DISPOSAL_ACTIONS.find((entry) => entry.id === action);
  const label = found?.label ?? "未知处置动作";
  return `确认：${label}${targetId.trim() ? ` · ${targetId.trim()}` : ""}`;
}

// ------------------------------------------------------------------ 端点调用

export function loadPreview(
  client: HostClient,
  materialId: string,
  action: string,
  targetId: string,
): Promise<MaterialDisposalPreviewView> {
  const query = new URLSearchParams({ action, target_id: targetId });
  return client.get<MaterialDisposalPreviewView>(
    `/api/v1/privacy/materials/${encodeURIComponent(materialId)}/disposal-preview?${query.toString()}`,
  );
}

/** 客户端生成处置号：同一次确认重试仍用它，才走得到宿主的回执重放。 */
export function newDisposalId(): string {
  const random = globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random()}`;
  return `disposal-${random}`;
}

export function executeDisposal(
  client: HostClient,
  materialId: string,
  input: {
    disposal_id: string;
    action: string;
    target_id: string;
    principal_id: string;
    reason: string;
  },
): Promise<{
  disposal_id: string;
  receipt: MaterialReceiptView;
  replayed: boolean;
  note: string;
}> {
  return client.post(
    `/api/v1/privacy/materials/${encodeURIComponent(materialId)}/disposals`,
    input,
  );
}

export function readReceipt(
  client: HostClient,
  materialId: string,
  disposalId: string,
): Promise<MaterialReceiptView> {
  return client.get<MaterialReceiptView>(
    `/api/v1/privacy/materials/${encodeURIComponent(materialId)}/disposals/${encodeURIComponent(disposalId)}/receipt`,
  );
}

/**
 * 恢复重放。`backup_through_ms` 为空时**不写 0**：0 是一个水位，会被宿主当成
 * 「水位已知且不晚于任何记录」，与「水位不可确认」正好相反。
 */
export function recoverDisposals(
  client: HostClient,
  materialId: string,
  runId: string,
  watermark: string,
): Promise<{ runs_open?: boolean; reads_open: boolean; note: string }> {
  const parsed = watermark.trim() === "" ? null : Number(watermark);
  const backupThroughMs =
    parsed != null && Number.isFinite(parsed) && parsed > 0 ? parsed : null;
  return client.post(
    `/api/v1/privacy/materials/${encodeURIComponent(materialId)}/recovery`,
    { run_id: runId, backup_through_ms: backupThroughMs },
  );
}

// ------------------------------------------------------------------ 组件

export const MaterialConsole = defineComponent({
  name: "MaterialConsole",
  props: {
    client: { type: Object as PropType<HostClient | null>, default: null },
  },
  setup(props) {
    const materialId = ref("");
    const targetId = ref("");
    const action = ref<string>(DISPOSAL_ACTIONS[0].id);
    const principalId = ref("");
    const preview = ref<MaterialDisposalPreviewView | null>(null);
    const receipt = ref<MaterialReceiptView | null>(null);
    /** 读回回执用的是处置号，不是观测时刻——后者只是回执里的一列。 */
    const disposalId = ref("");
    const message = ref("");
    const busy = ref(false);
    const runId = ref("");
    const watermark = ref("");

    async function onPreview(): Promise<void> {
      const client = props.client;
      if (!client) return;
      busy.value = true;
      message.value = "";
      receipt.value = null;
      try {
        // 先清空旧预览：拿不到新事实时不能把上一份结论留在这里冒充当前结论。
        preview.value = null;
        preview.value = await loadPreview(
          client,
          materialId.value.trim(),
          action.value,
          targetId.value.trim(),
        );
      } catch (error) {
        message.value = error instanceof Error ? error.message : "预览读取失败";
      } finally {
        busy.value = false;
      }
    }

    async function onExecute(): Promise<void> {
      const client = props.client;
      if (!client || !preview.value) return;
      busy.value = true;
      message.value = "";
      try {
        const result = await executeDisposal(client, materialId.value.trim(), {
          disposal_id: newDisposalId(),
          action: action.value,
          target_id: targetId.value.trim(),
          principal_id: principalId.value.trim(),
          reason: "设置页人工确认",
        });
        receipt.value = result.receipt;
        disposalId.value = result.disposal_id;
        message.value = result.replayed
          ? "这一条处置此前已登记，展示的是当时冻结的回执"
          : result.note;
      } catch (error) {
        message.value = error instanceof Error ? error.message : "处置被拒绝";
      } finally {
        busy.value = false;
      }
    }

    async function onReadReceipt(): Promise<void> {
      const client = props.client;
      if (!client || !disposalId.value) return;
      busy.value = true;
      try {
        // 回执按处置号读回；界面不保存第二个「最新结论」。
        receipt.value = await readReceipt(client, materialId.value.trim(), disposalId.value);
      } catch (error) {
        message.value = error instanceof Error ? error.message : "回执读取失败";
      } finally {
        busy.value = false;
      }
    }

    async function onRecover(): Promise<void> {
      const client = props.client;
      if (!client) return;
      busy.value = true;
      message.value = "";
      try {
        const result = await recoverDisposals(
          client,
          materialId.value.trim(),
          runId.value.trim(),
          watermark.value,
        );
        message.value = result.reads_open
          ? "重放完成，读取已开放"
          : "重放完成，但水位不可确认：对外读取保持受限";
      } catch (error) {
        message.value = error instanceof Error ? error.message : "恢复被拒绝";
      } finally {
        busy.value = false;
      }
    }

    return () =>
      h("section", { class: "card material-console" }, [
        h("h2", null, "材料处置"),
        h("p", { class: "hint" }, "预览只读；执行需要逐项确认，回执冻结后不随环境重算。"),
        h("label", null, [
          "材料标识 ",
          h("input", {
            "data-role": "material-id",
            value: materialId.value,
            onInput: (event: Event) => {
              materialId.value = (event.target as HTMLInputElement).value;
            },
          }),
        ]),
        h("label", null, [
          "目标标识 ",
          h("input", {
            "data-role": "target-id",
            value: targetId.value,
            onInput: (event: Event) => {
              targetId.value = (event.target as HTMLInputElement).value;
            },
          }),
        ]),
        h(
          "div",
          { class: "actions", role: "group" },
          DISPOSAL_ACTIONS.map((entry) =>
            h("label", { key: entry.id }, [
              h("input", {
                type: "radio",
                name: "material-disposal-action",
                value: entry.id,
                checked: action.value === entry.id,
                onChange: () => {
                  action.value = entry.id;
                  preview.value = null;
                  receipt.value = null;
                },
              }),
              ` ${entry.label}`,
            ]),
          ),
        ),
        h("p", { class: "hint" }, DISPOSAL_ACTIONS.find((e) => e.id === action.value)?.hint ?? ""),
        h(
          "button",
          {
            "data-role": "preview-disposal",
            type: "button",
            disabled: busy.value || !props.client,
            onClick: onPreview,
          },
          "读取影响预览",
        ),
        preview.value
          ? h("div", { "data-section": "disposal-preview" }, [
              h("p", null, summaryLine(preview.value)),
              ...impactLines(preview.value).map((line, index) =>
                h("p", {
                  key: `impact-${index}`,
                  "data-inconclusive": line.inconclusive ? "true" : "false",
                }, `${line.label}：${line.value}`),
              ),
              h("p", null, `对外读取：${preview.value.reads_open ? "开放" : "受限"}`),
              ...preview.value.blockers.map((blocker, index) =>
                h("p", { key: `blocker-${index}`, class: "error" }, blocker),
              ),
              h(
                "button",
                {
                  "data-role": "confirm-disposal",
                  type: "button",
                  disabled: busy.value,
                  onClick: onExecute,
                },
                confirmText(action.value, targetId.value),
              ),
            ])
          : h("p", { "data-role": "preview-empty" }, "尚未读取预览；此时没有可确认的处置。"),
        receipt.value
          ? h("div", { "data-section": "disposal-receipt" }, [
              h("p", null, `${receipt.value.outcome_label} · 逐项 ${receipt.value.items.length} 条`),
              ...receiptLines(receipt.value).map((line, index) =>
                h("p", {
                  key: `receipt-${index}`,
                  "data-inconclusive": line.inconclusive ? "true" : "false",
                }, `${line.label}：${line.value}`),
              ),
              h(
                "button",
                {
                  "data-role": "read-receipt",
                  type: "button",
                  disabled: busy.value || !disposalId.value,
                  onClick: onReadReceipt,
                },
                "读回同一份回执",
              ),
            ])
          : null,
        h("h3", null, "恢复"),
        h("p", { class: "hint" }, "水位留空或无效将限制对外读取；重放仍会全量执行。"),
        h("label", null, [
          "恢复批次 ",
          h("input", {
            "data-role": "recovery-run",
            value: runId.value,
            onInput: (event: Event) => {
              runId.value = (event.target as HTMLInputElement).value;
            },
          }),
        ]),
        h("label", null, [
          "备份水位（Unix ms，可留空） ",
          h("input", {
            "data-role": "recovery-watermark",
            value: watermark.value,
            onInput: (event: Event) => {
              watermark.value = (event.target as HTMLInputElement).value;
            },
          }),
        ]),
        h(
          "button",
          {
            "data-role": "recover-disposals",
            type: "button",
            disabled: busy.value || !props.client,
            onClick: onRecover,
          },
          "重放处置记录",
        ),
        message.value ? h("p", { class: "notice", role: "status" }, message.value) : null,
      ]);
  },
});


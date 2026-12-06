import assert from "node:assert/strict";
import test from "node:test";

import { h } from "vue";
import { renderToString } from "vue/server-renderer";

import type { HostClient } from "./api.js";
import type {
  MaterialDisposalPreviewView,
  MaterialReceiptView,
} from "./generated/api.js";
import {
  DISPOSAL_ACTIONS,
  MaterialConsole,
  confirmText,
  executeDisposal,
  impactLines,
  loadPreview,
  receiptLines,
  recoverDisposals,
  summaryLine,
} from "./material.js";

const preview: MaterialDisposalPreviewView = {
  action: "delete-material",
  action_label: "删除源材料",
  blockers: ["保留期未到（2000 之前不删）"],
  cleared: 1,
  items: [
    {
      area: "cache",
      clearance: "unknown",
      clearance_label: "不明",
      detail: "未登记材料级缓存",
      redacted: false,
      label: "缓存",
    },
    {
      area: "backups",
      clearance: "uncontrolled",
      clearance_label: "无法控制",
      detail: "备份中的副本无法按材料粒度清除",
      redacted: false,
      label: "备份中的副本",
    },
    {
      area: "other-targets",
      clearance: "cleared",
      clearance_label: "已清理",
      detail: "没有其他目标引用",
      redacted: false,
      label: "其他目标的引用",
    },
  ],
  last_recovery: null,
  material_id: "mat-1",
  pending: 0,
  reads_open: true,
  uncontrolled: 2,
  unknown: 3,
};

const receipt: MaterialReceiptView = {
  action: "delete-material",
  cleared: 1,
  irreversible: 1,
  items: [
    {
      area: "cache",
      detail: "没有登记，进度未明",
      due_at_ms: null,
      label: "缓存",
      redacted: false,
      state: "unconfirmed",
      state_label: "待核对",
    },
    {
      area: "backups",
      detail: "到期后由备份策略处理",
      due_at_ms: 2000,
      label: "备份中的副本",
      redacted: false,
      state: "scheduled",
      state_label: "到期处理",
    },
  ],
  observed_at_ms: 1000,
  outcome: "refused",
  outcome_label: "被拒绝，未执行",
  pending: 0,
  scheduled: 1,
  unconfirmed: 1,
};

class FakeClient {
  calls: Array<{ method: string; path: string; body?: unknown }> = [];
  constructor(
    private readonly onGet: (path: string) => unknown = () => preview,
    private readonly onPost: (path: string, body: unknown) => unknown = () => ({
      disposal_id: "d-1",
      receipt,
      replayed: false,
    }),
  ) {}

  async get<T>(path: string): Promise<T> {
    this.calls.push({ method: "GET", path });
    return this.onGet(path) as T;
  }
  async post<T>(path: string, body: unknown): Promise<T> {
    this.calls.push({ method: "POST", path, body });
    return this.onPost(path, body) as T;
  }
}

function asClient(fake: FakeClient): HostClient {
  return fake as unknown as HostClient;
}

test("影响项把不明与无法控制标出来，不写成已清理", () => {
  const lines = impactLines(preview);
  assert.deepEqual(
    lines.map((line) => line.inconclusive),
    [true, true, false],
  );
  assert.match(lines[0]!.value, /不明（宿主未确认）/);
  assert.ok(!lines[0]!.value.includes("已清理"), "不明不能被写成已清理");
  assert.match(lines[1]!.value, /无法控制/);
  assert.equal(summaryLine(preview), "已清理 1 / 待到期 0 / 无法控制 2 / 不明 3");
});

test("回执逐项五态：到期时刻与待核对都不丢", () => {
  const lines = receiptLines(receipt);
  assert.deepEqual(
    lines.map((line) => line.inconclusive),
    [true, false],
  );
  assert.match(lines[0]!.value, /待核对/);
  assert.match(lines[1]!.value, /到期处理（到期 2000）/);
});

test("确认文案写清动作与目标；未知动作不冒充某个动作", () => {
  assert.equal(confirmText("remove-reference", "target-a"), "确认：从目标移除引用 · target-a");
  assert.equal(confirmText("delete-material", ""), "确认：删除源材料");
  assert.equal(confirmText("not-an-action", "t"), "确认：未知处置动作 · t");
  assert.deepEqual(
    DISPOSAL_ACTIONS.map((entry) => entry.id),
    ["remove-reference", "revoke-access", "delete-material"],
  );
});

test("预览与执行走真实端点，动作传稳定标识而不是中文标签", async () => {
  const fake = new FakeClient();
  const got = await loadPreview(asClient(fake), "mat-1", "remove-reference", "target-a");
  assert.equal(got, preview);
  assert.equal(
    fake.calls[0]!.path,
    "/api/v1/privacy/materials/mat-1/disposal-preview?action=remove-reference&target_id=target-a",
  );

  await executeDisposal(asClient(fake), "mat-1", {
    disposal_id: "d-1",
    action: "remove-reference",
    target_id: "target-a",
    principal_id: "",
    reason: "设置页人工确认",
  });
  assert.deepEqual(fake.calls[1]!, {
    method: "POST",
    path: "/api/v1/privacy/materials/mat-1/disposals",
    body: {
      disposal_id: "d-1",
      action: "remove-reference",
      target_id: "target-a",
      principal_id: "",
      reason: "设置页人工确认",
    },
  });
});

test("恢复水位留空传 null，绝不传 0 冒充已知水位", async () => {
  const fake = new FakeClient();
  await recoverDisposals(asClient(fake), "mat-1", "run-1", "");
  assert.deepEqual(fake.calls[0]!.body, {
    run_id: "run-1",
    backup_through_ms: null,
  });
  await recoverDisposals(asClient(fake), "mat-1", "run-2", "2000");
  assert.deepEqual(fake.calls[1]!.body, {
    run_id: "run-2",
    backup_through_ms: 2000,
  });
  // 非数字与负数都不是水位。
  await recoverDisposals(asClient(fake), "mat-1", "run-3", "abc");
  assert.equal(
    (fake.calls[2]!.body as { backup_through_ms: number | null }).backup_through_ms,
    null,
  );
});

test("设置页初始只有预览入口，没有可点的确认处置按钮", async () => {
  const html = await renderToString(h(MaterialConsole, { client: null }));
  assert.match(html, /材料处置/);
  assert.match(html, /尚未读取预览；此时没有可确认的处置。/);
  assert.match(html, /data-role="preview-disposal"/);
  assert.ok(!html.includes("data-role=\"confirm-disposal\""), "没读过预览就不能确认");
  assert.match(html, /水位留空或无效将限制对外读取/);
});

/**
 * 「执行节点」页的纯逻辑：只做输入规范化与请求体装配，不碰 DOM、不碰凭据。
 *
 * 本页调用的是 `/_bod/node/*` 控制面端点，鉴权用宿主会话密钥（`postControl`），
 * 不能用产品主体令牌替代。响应形状以宿主当前控制面为准；生成物里没有这些内部
 * 管理端点，所以这里只声明视图需要的字段，不复制 bod-execution 契约枚举。
 */

export interface PairingView {
  request_id: string;
  node_id: string;
  key_id: string;
  public_key_fingerprint: string;
  platform: { os: string; arch: string };
  state: string;
  created_at: string;
  expires_at: string;
}

export interface IntentView {
  intent_id: string;
  node_id: string;
  run_id: string;
  request_event_id: string;
  request_digest: string;
  state: string;
  decision?: string | null;
  reason_code?: string | null;
  created_at: string;
  decided_at?: string | null;
}

export interface AssignmentForm {
  projectId: string;
  adapterId: string;
  workPackageId: string;
  workPackageRevision: string;
  baseRevision: string;
  pathHint: string;
  instructions: string;
  isolation: string;
  allowedPaths: string;
  allowedActions: string;
}

export type Built<T> = { ok: true; value: T } | { ok: false; error: string };

/** 项目 ID 允许逗号、空格或换行分隔；去空、去重，顺序保持输入顺序。 */
export function parseProjectIds(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(/[\s,]+/)) {
    const value = raw.trim();
    if (value.length === 0 || seen.has(value)) continue;
    seen.add(value);
    out.push(value);
  }
  return out;
}

export function intentDecisionBody(
  decision: "allow" | "deny",
  allowMinutes: number,
  nowMs: number,
): { decision: string; reason_code: string; allow_expires_at?: string } {
  if (decision === "deny") {
    return { decision, reason_code: "denied_by_user" };
  }
  const minutes = Number.isFinite(allowMinutes) && allowMinutes > 0 ? allowMinutes : 5;
  return {
    decision,
    reason_code: "approved",
    allow_expires_at: new Date(nowMs + minutes * 60_000).toISOString(),
  };
}

export function buildAssignment(form: AssignmentForm): Built<Record<string, unknown>> {
  const project = form.projectId.trim();
  const adapter = form.adapterId.trim();
  const workPackage = form.workPackageId.trim();
  const revision = Number(form.workPackageRevision);
  const base = form.baseRevision.trim();
  if (!project) return { ok: false, error: "项目标识必填" };
  if (!adapter) return { ok: false, error: "适配器 ID 必填" };
  if (!workPackage) return { ok: false, error: "工作包标识必填" };
  if (!Number.isInteger(revision) || revision < 0) {
    return { ok: false, error: "工作包修订必须是非负整数" };
  }
  if (!base) return { ok: false, error: "基线 revision 必填" };
  const allowedPaths = form.allowedPaths
    .split(/[\n,]+/)
    .map((item) => item.trim())
    .filter((item) => item.length > 0);
  const allowedActions = form.allowedActions
    .split(/[\s,]+/)
    .map((item) => item.trim())
    .filter((item) => item.length > 0);
  if (allowedActions.length === 0) {
    return { ok: false, error: "至少允许一个动作；空白 scope 会让节点拒绝所有受限动作" };
  }
  for (const action of allowedActions) {
    if (!["file.write", "file.delete", "terminal.exec", "network"].includes(action)) {
      return { ok: false, error: `未知动作 ${action}：只能填契约闭集里的四项` };
    }
  }
  return {
    ok: true,
    value: {
      project_id: project,
      adapter_id: adapter,
      work_package_id: workPackage,
      work_package_revision: revision,
      isolation_required: form.isolation.trim() || "process",
      workspace: {
        base_revision: base,
        ...(form.pathHint.trim() ? { path_hint: form.pathHint.trim() } : {}),
      },
      scope: { allowed_paths: allowedPaths, allowed_actions: allowedActions },
      instructions: form.instructions.trim(),
      trigger: "manual",
      session_strategy: "per-attempt",
      decision_timeout_ms: 30_000,
    },
  };
}

export function describePairing(row: PairingView): string {
  return `${row.node_id} · ${row.platform.os}/${row.platform.arch} · 指纹 ${row.public_key_fingerprint}`;
}

export function describeIntent(row: IntentView): string {
  const verdict = row.decision ? `${row.decision}/${row.reason_code ?? ""}` : row.state;
  return `${row.run_id} · ${row.intent_id} · ${verdict}`;
}

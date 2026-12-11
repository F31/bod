/**
 * 原生桥接闸门：前端只经这一处、只调白名单里的命令。
 *
 * 为什么要有这一层：`__TAURI_INTERNALS__.invoke` 能调到壳里**任何**已注册的命令，
 * 而壳有能力碰到宿主进程与它的文件。业务读写一旦从这条路上走，就等于绕过了宿主
 * 产品接口的鉴权、幂等与审计——「写入经宿主」这条不再成立，且从代码上再也查不出
 * 哪次写入没被受理。所以这里只放两件事：
 *
 * 1. 可公开的连接事实（`connection_status`）——给人看的；
 * 2. 宿主会话密钥（`host_session`）——只进请求头；
 * 3. 短期主体令牌（`subject_session`）——壳用长期凭据换来的，只进请求头。
 *
 * 业务写（交办、保存草稿、提交、决定）一律走 `api.ts` 的宿主 HTTP 接口，
 * 不在这里开口子。`bridge.test.ts` 里有一条静态扫描用例守着这条（业务文件里出现
 * `invoke` 或 `__TAURI_INTERNALS__` 就红），`cargo xtask verify` 另有 `[G-1e]`
 * 比对这里的命令集合与壳侧 `generate_handler!` 是否一致。
 */

/** 允许被前端调用的命令。改这里之前先想清楚：它会让业务写绕过宿主。 */
export const BRIDGE_COMMANDS = [
  "connection_status",
  "host_session",
  "subject_session",
] as const;

export type BridgeCommand = (typeof BRIDGE_COMMANDS)[number];

/** `connection_status` 的形状：只含可公开事实，没有凭据。 */
export interface RawConnectionStatus {
  address: string;
  pid: number;
  instance_id: string;
  spawned_by_desktop: boolean;
  close_action: string;
}

/** `host_session` 的形状。密钥只在这里出现一次，随后闭进客户端。 */
export interface RawHostSession {
  address: string;
  session_key: string;
}

/** `subject_session` 的形状。没有配置长期凭据时返回 `null`。 */
export interface RawSubjectSession {
  token: string;
  expires_at_ms: number;
}

interface TauriInternals {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
}

export interface HostBridge {
  status(): Promise<RawConnectionStatus>;
  session(): Promise<RawHostSession>;
  subjectSession(): Promise<RawSubjectSession | null>;
}

/**
 * 白名单的实际执行点。
 *
 * 单独抽出来是为了让「白名单会拒」有可跑的用例：包装函数把命令名写死了，
 * 它们本身永远不会越界，于是「越界会怎样」只能在这一层验。
 */
export function assertBridgeCommand(command: string): void {
  if (!(BRIDGE_COMMANDS as readonly string[]).includes(command)) {
    throw new Error(`桥接命令不在白名单：${command}`);
  }
}

function call<T>(
  source: TauriInternals,
  command: BridgeCommand,
): Promise<T> {
  assertBridgeCommand(command);
  return source.invoke<T>(command);
}

function detectSource(): TauriInternals | undefined {
  return (globalThis as unknown as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
}

/**
 * 取桥接。没有原生宿主时返回 `null`——调用方据此显示「未在桌面壳中运行」，
 * 而不是退回模拟数据。
 */
export function connectBridge(
  source: TauriInternals | undefined = detectSource(),
): HostBridge | null {
  if (!source) {
    return null;
  }
  return {
    status: () => call<RawConnectionStatus>(source, "connection_status"),
    session: () => call<RawHostSession>(source, "host_session"),
    subjectSession: () =>
      call<RawSubjectSession | null>(source, "subject_session"),
  };
}

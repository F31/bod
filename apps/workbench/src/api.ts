/**
 * 宿主产品接口的最小客户端。
 *
 * 三条约束来自 ADR-0012 与 workbench-client 的「客户端只经宿主 API 读写」：
 * 1. 只走 HTTP。原生桥接只交地址与凭据，不代理业务读写，也不碰业务库。
 * 2. 凭据只进内存。会话密钥不渲染、不进 `console`、不进错误文案；
 *    界面能看到的只有宿主返回的稳定码与脱敏后的原因。
 * 3. 错误按码分支。`reason` 是给人看的，代码路径不许拿它做判断。
 */

import { redact } from "./connection.js";

/** 连接事实：地址来自 `connection_status`，密钥来自 `host_session`。 */
export interface HostEndpoint {
  /** 形如 `127.0.0.1:53001`，也接受已带 scheme 的写法。 */
  address: string;
  /** 握手换来的会话密钥。只用于 `Authorization` 头。 */
  sessionKey: string;
  /**
   * 有主体凭据时返回短期令牌；返回 `null` 表示继续用会话密钥。
   * 每次请求都可能调用（令牌过期时重新换），但令牌只闭在客户端内部。
   */
  subjectToken?: () => Promise<string | null>;
}

/** 宿主错误体的形状（`ErrorResponse`）。 */
export interface HostErrorBody {
  error?: string;
  reason?: string;
}

/** 宿主按稳定码拒绝时抛这个；`status` 是 HTTP 状态，`code` 是机器可读码。 */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  readonly reason?: string;
  /**
   * 宿主给的响应体原文（已解析成对象）。
   *
   * 只有需要读结构化拒绝体时才用得到（例如 409 的 `expected_revision` / `current_revision`）。
   * **不要**直接渲染：这里没有做脱敏，展示一律走 `describeError` 或调用方自己的文案。
   */
  readonly payload?: unknown;

  constructor(status: number, code: string, reason?: string, payload?: unknown) {
    super(reason ? `${code}：${reason}` : code);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
    this.reason = reason;
    this.payload = payload;
  }
}

/**
 * 地址归一：宿主描述里写的是 `host:port`，浏览器要的是绝对 URL。
 *
 * 不在这里补默认端口、也不猜 scheme 之外的协议——猜错会让错误发生在
 * 「连上了别的服务」而不是「连不上宿主」。
 */
export function baseUrl(address: string): string {
  const trimmed = address.trim();
  if (/^https?:\/\//i.test(trimmed)) {
    return trimmed.replace(/\/+$/, "");
  }
  return `http://${trimmed}`;
}

/** 幂等键：同一次「重试」要落回同一次受理，所以键由界面持有、不由请求现生成。 */
export function newIdempotencyKey(prefix: string): string {
  const random =
    typeof globalThis.crypto?.randomUUID === "function"
      ? globalThis.crypto.randomUUID()
      : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
  return `${prefix}-${random}`;
}

/** 把任意异常变成一行可展示文本：错误文本可能混入凭据，统一脱敏。 */
export function describeError(error: unknown): string {
  if (error instanceof ApiError) {
    return redact(String(error.message));
  }
  return redact(error instanceof Error ? error.message : String(error));
}

export interface HostClient {
  get<T>(path: string): Promise<T>;
  post<T>(path: string, body: unknown): Promise<T>;
  /** 控制面端点只认宿主会话密钥；不得用产品主体令牌替代。 */
  getControl<T>(path: string): Promise<T>;
  postControl<T>(path: string, body: unknown): Promise<T>;
}

/**
 * 建客户端。`sessionKey` 闭在函数作用域里：不挂在返回对象上，
 * 于是组件即便把 client 丢进响应式状态也不会把密钥渲染出来。
 */
export function createClient(endpoint: HostEndpoint): HostClient {
  const root = baseUrl(endpoint.address);

  async function authorization(): Promise<string> {
    const token = endpoint.subjectToken ? await endpoint.subjectToken() : null;
    return `Bearer ${token ?? endpoint.sessionKey}`;
  }

  async function request<T>(
    method: string,
    path: string,
    body?: unknown,
    control = false,
  ): Promise<T> {
    const response = await fetch(`${root}${path}`, {
      method,
      headers: {
        accept: "application/json",
        authorization: control
          ? `Bearer ${endpoint.sessionKey}`
          : await authorization(),
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      // 显式 omit：产品接口不靠 cookie 认人，带凭据模式只会让 CORS 语义更绕。
      credentials: "omit",
      cache: "no-store",
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });

    const text = await response.text();
    let payload: unknown;
    if (text.length > 0) {
      try {
        payload = JSON.parse(text) as unknown;
      } catch {
        // 非 JSON 只可能来自传输层故障（代理页、截断）。不当成业务错误码处理。
        throw new ApiError(response.status, "BOD_RESPONSE_NOT_JSON");
      }
    }

    if (!response.ok) {
      const body = (payload ?? {}) as HostErrorBody;
      // 拒绝体原样挂在错误上：409 的两个修订号只在体里，界面要按它说「差在哪」。
      throw new ApiError(response.status, body.error ?? "BOD_HTTP_ERROR", body.reason, payload);
    }
    return payload as T;
  }

  return {
    get: <T>(path: string) => request<T>("GET", path),
    post: <T>(path: string, body: unknown) => request<T>("POST", path, body),
    getControl: <T>(path: string) => request<T>("GET", path, undefined, true),
    postControl: <T>(path: string, body: unknown) =>
      request<T>("POST", path, body, true),
  };
}

import test from "node:test";
import assert from "node:assert/strict";

import { ApiError, baseUrl, createClient, describeError, newIdempotencyKey } from "./api.js";

test("baseUrl 只补缺失的 scheme，不改已写明的地址", () => {
  assert.equal(baseUrl("127.0.0.1:53001"), "http://127.0.0.1:53001");
  assert.equal(baseUrl("  http://127.0.0.1:53001/  "), "http://127.0.0.1:53001");
  assert.equal(baseUrl("https://host.example"), "https://host.example");
});

test("幂等键每次不同且带前缀", () => {
  const first = newIdempotencyKey("assign");
  const second = newIdempotencyKey("assign");
  assert.match(first, /^assign-/);
  assert.notEqual(first, second, "两次点击必须是两个键，否则第二次会被当成重放");
});

test("客户端把密钥放进 Authorization 而不是 URL", async () => {
  const seen: { url: string; init: RequestInit }[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
    seen.push({ url: String(input), init: init ?? {} });
    return new Response(JSON.stringify({ ok: true }), { status: 200 });
  }) as typeof fetch;

  try {
    const client = createClient({ address: "127.0.0.1:53001", sessionKey: "s3cret" });
    const body = { draft_id: "draft-1" };
    const value = await client.post<{ ok: boolean }>("/api/v1/x", body);
    assert.equal(value.ok, true);

    const call = seen[0];
    assert.ok(call);
    assert.equal(call.url, "http://127.0.0.1:53001/api/v1/x");
    assert.ok(!call.url.includes("s3cret"), "密钥不得出现在 URL 里");
    const headers = call.init.headers as Record<string, string>;
    assert.equal(headers.authorization, "Bearer s3cret");
    assert.equal(headers["content-type"], "application/json");
    assert.equal(call.init.credentials, "omit");
    assert.equal(call.init.body, JSON.stringify(body));
  } finally {
    globalThis.fetch = original;
  }
});

test("有主体令牌时用它，没有时才回退会话密钥", async () => {
  const seen: RequestInit[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (_input: string | URL | Request, init?: RequestInit) => {
    seen.push(init ?? {});
    return new Response(JSON.stringify({ ok: true }), { status: 200 });
  }) as typeof fetch;

  try {
    let calls = 0;
    const client = createClient({
      address: "127.0.0.1:53001",
      sessionKey: "s3cret",
      subjectToken: async () => {
        calls += 1;
        return "subject-token";
      },
    });
    await client.get("/api/v1/one");
    await client.get("/api/v1/two");
    const headers = seen.map(
      (init) => (init.headers as Record<string, string>).authorization,
    );
    assert.deepEqual(headers, ["Bearer subject-token", "Bearer subject-token"]);
    assert.equal(calls, 2, "每次请求都问一次，过期由提供方重换");

    const fallback = createClient({
      address: "127.0.0.1:53001",
      sessionKey: "fallback",
      subjectToken: async () => null,
    });
    await fallback.get("/api/v1/three");
    const last = seen[seen.length - 1]?.headers as Record<string, string>;
    assert.equal(last.authorization, "Bearer fallback");
  } finally {
    globalThis.fetch = original;
  }
});

test("宿主拒绝映射成带稳定码的 ApiError，GET 不带 Content-Type", async () => {
  const seen: RequestInit[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (_input: string | URL | Request, init?: RequestInit) => {
    seen.push(init ?? {});
    return new Response(
      JSON.stringify({ error: "BOD_INVALID_ARGUMENT", reason: "字段缺失" }),
      { status: 422 },
    );
  }) as typeof fetch;

  try {
    const client = createClient({ address: "127.0.0.1:53001", sessionKey: "s" });
    await assert.rejects(
      () => client.get("/api/v1/y"),
      (error: unknown) =>
        error instanceof ApiError &&
        error.status === 422 &&
        error.code === "BOD_INVALID_ARGUMENT" &&
        error.reason === "字段缺失",
    );
    const headers = seen[0]?.headers as Record<string, string>;
    assert.equal(headers["content-type"], undefined, "GET 没有请求体，不该声明 JSON");
  } finally {
    globalThis.fetch = original;
  }
});

test("非 JSON 响应不冒充业务错误码", async () => {
  const original = globalThis.fetch;
  globalThis.fetch = (async () => new Response("<html>proxy</html>", { status: 502 })) as typeof fetch;
  try {
    const client = createClient({ address: "127.0.0.1:1", sessionKey: "s" });
    await assert.rejects(
      () => client.get("/api/v1/z"),
      (error: unknown) => error instanceof ApiError && error.code === "BOD_RESPONSE_NOT_JSON",
    );
  } finally {
    globalThis.fetch = original;
  }
});

test("错误文本展示前脱敏", () => {
  const text = describeError(new ApiError(500, "BOD_INTERNAL", "token sk-abcdefgh1234 leaked"));
  assert.match(text, /<redacted>/);
  assert.ok(!text.includes("sk-abcdefgh1234"), text);
});

test("控制面调用只认宿主会话密钥，即使有主体令牌也不用它", async () => {
  const seen: RequestInit[] = [];
  const original = globalThis.fetch;
  globalThis.fetch = (async (_input: string | URL | Request, init?: RequestInit) => {
    seen.push(init ?? {});
    return new Response(JSON.stringify({ items: [] }), { status: 200 });
  }) as typeof fetch;
  try {
    const client = createClient({
      address: "127.0.0.1:53001",
      sessionKey: "session-key",
      subjectToken: async () => "subject-token",
    });
    await client.getControl("/_bod/node/pairings");
    await client.postControl("/_bod/node/pairing-codes", {});
    const headers = seen.map(
      (init) => (init.headers as Record<string, string>).authorization,
    );
    assert.deepEqual(headers, ["Bearer session-key", "Bearer session-key"]);
  } finally {
    globalThis.fetch = original;
  }
});

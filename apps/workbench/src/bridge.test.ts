import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  BRIDGE_COMMANDS,
  assertBridgeCommand,
  connectBridge,
} from "./bridge.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));

/** 编译产物在 `.test-build/`，源码在 `src/`：向上找到含 `src/bridge.ts` 的那层。 */
function sourceRoot(): string {
  let dir = HERE;
  for (let i = 0; i < 6; i += 1) {
    const candidate = path.join(dir, "src");
    if (fs.existsSync(path.join(candidate, "bridge.ts"))) {
      return candidate;
    }
    dir = path.dirname(dir);
  }
  throw new Error(`找不到 src 目录（起点 ${HERE}）`);
}

function walk(dir: string, out: string[]): void {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walk(full, out);
      continue;
    }
    out.push(full);
  }
}

interface FakeBridge {
  sent: string[];
  source: {
    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  };
}

/** 记录命令名的假桥接：用来证明「实际发出去的只有白名单里的」。 */
function fakeBridge(): FakeBridge {
  const sent: string[] = [];
  const source = {
    async invoke<T>(command: string): Promise<T> {
      sent.push(command);
      if (command === "connection_status") {
        return {
          address: "127.0.0.1:53001",
          pid: 42,
          instance_id: "inst-1",
          spawned_by_desktop: false,
          close_action: "detach",
        } as T;
      }
      if (command === "host_session") {
        return { address: "127.0.0.1:53001", session_key: "k" } as T;
      }
      if (command === "subject_session") {
        return { token: "st", expires_at_ms: 1 } as T;
      }
      throw new Error(`假桥接收到未预期的命令：${command}`);
    },
  };
  return { sent, source };
}

test("没有原生宿主时返回 null，不退回模拟数据", () => {
  const holder = globalThis as unknown as { __TAURI_INTERNALS__?: unknown };
  assert.equal(holder.__TAURI_INTERNALS__, undefined, "本测试假定不在桌面壳内运行");
  assert.equal(connectBridge(), null);
});

test("白名单只含三条只读命令，没有留给业务写的口子", () => {
  assert.deepEqual([...BRIDGE_COMMANDS], [
    "connection_status",
    "host_session",
    "subject_session",
  ]);
});

test("包装函数实际发出的命令集合等于白名单", async () => {
  const fake = fakeBridge();
  const bridge = connectBridge(fake.source);
  assert.ok(bridge);

  await bridge.status();
  await bridge.session();
  await bridge.subjectSession();

  assert.deepEqual(fake.sent, [...BRIDGE_COMMANDS]);
});

test("桥接对象只暴露三个能力，凭据不挂在对象上", async () => {
  const fake = fakeBridge();
  const bridge = connectBridge(fake.source);
  assert.ok(bridge);

  assert.deepEqual(Object.keys(bridge).sort(), [
    "session",
    "status",
    "subjectSession",
  ]);
  const session = await bridge.session();
  assert.equal(session.session_key, "k");
  assert.ok(
    !Object.values(bridge).some((value) => String(value).includes("k")),
    "能力本身不能把密钥带出来",
  );
});

test("白名单会拒：越界命令在调用前就抛错，不发出任何请求", async () => {
  assert.throws(() => assertBridgeCommand("read_file"), /不在白名单/);
  assert.throws(() => assertBridgeCommand("history_list"), /不在白名单/);
  assert.doesNotThrow(() => assertBridgeCommand("connection_status"));

  // 拒发生在 `invoke` 之前：假桥接收不到任何东西。
  const fake = fakeBridge();
  assert.throws(() => assertBridgeCommand("workspace_write"));
  assert.deepEqual(fake.sent, []);
});

test("业务代码不碰原生桥接：invoke 只允许出现在 bridge.ts", () => {
  const root = sourceRoot();
  const files: string[] = [];
  walk(root, files);

  const offenders: { file: string; hit: string }[] = [];
  for (const file of files) {
    const name = path.basename(file);
    if (name === "bridge.ts" || name.endsWith(".test.ts")) {
      continue;
    }
    // 生成类型是契约产物，不该手写也不该出现调用。
    if (file.split(path.sep).includes("generated")) {
      continue;
    }
    if (!name.endsWith(".ts") && !name.endsWith(".vue")) {
      continue;
    }
    const text = fs.readFileSync(file, "utf8");
    for (const hit of ["__TAURI_INTERNALS__", "invoke<", "invoke("]) {
      if (text.includes(hit)) {
        offenders.push({ file: path.relative(root, file), hit });
      }
    }
  }

  assert.deepEqual(
    offenders,
    [],
    `业务代码绕过宿主 API 直调原生桥接：${JSON.stringify(offenders)}`,
  );
});

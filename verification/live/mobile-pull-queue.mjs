/**
 * PM-T1 / PM-T4 实机留证：真浏览器 + 真宿主 + 真 HTTP，不留模拟数据。
 *
 * 这个脚本不入产品路径，只在本地跑一次并把读数写进报告：设备、浏览器版本、视口、
 * 角色权限、操作前后修订、回执、外调次数。
 *
 * 前置：
 *   1. `cargo build -p bod`（宿主二进制要新：`serve` 的 `--allow-origin` 是 1.10 加的）
 *   2. `cd apps/workbench && npm run build`（dist 是这里要服务的产物）
 *   3. `npm i playwright`（装在任何本脚本能解析到的 node_modules 里；浏览器用本机已装的
 *      Edge，不下载 Playwright 自带的 Chromium——那台机器的下载常被网络挡掉）。
 *      不进 devDependencies：这不是产品依赖，也不该让 `npm ci` 为一次留证多装 100MB。
 *   4. `BOD_DB` 指向一个**已建好 schema 的库**：宿主不替不存在的库建 schema，
 *      CLI 也没有建库命令。真窗口回归跑完会在 `%TEMP%\bod-window-smoke-*\` 留下现成的库。
 *
 * 运行：
 *   BOD_BIN=... BOD_DIST=... BOD_DB=... node verification/live/mobile-pull-queue.mjs
 *
 * 读数写进 `BOD_E2E_OUT`（默认 `<temp>/bod-e2e-out`），`facts.json` 里 `passed` 为真
 * 才算通过。
 *
 * 它做三件容易被「单元测试全绿」掩盖的事：
 * 1. 用真实 Chromium 渲染构建产物（不是 jsdom，也不是 WebView2 的替身）；
 * 2. 连的是真 `bod serve`（真 SQLite、真鉴权、真 CORS 白名单）；
 * 3. 记录「回前台同步」在真实组件上到底发没发请求（事件源是注入的，读数里标出来）。
 */

import { spawn } from "node:child_process";
import { createReadStream, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { arch, cpus, hostname, release, tmpdir, totalmem, type as osType } from "node:os";
import { extname, join, resolve } from "node:path";
import { chromium } from "playwright";

/** 仓库根：本脚本在 `verification/live/`。默认值都从这里算，不写死某台机器的路径。 */
const REPO = resolve(new URL("../..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"));
const BOD =
  process.env.BOD_BIN ??
  join(REPO, "target", "debug", process.platform === "win32" ? "bod.exe" : "bod");
const DIST = process.env.BOD_DIST ?? join(REPO, "apps", "workbench", "dist");
const OUT = process.env.BOD_E2E_OUT ?? join(tmpdir(), "bod-e2e-out");
const PROJECT = "project-1";
const COMPANY = "company-default";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function must(cond, message) {
  if (!cond) throw new Error(message);
}

async function waitFor(check, timeoutMs, label) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const value = await check();
    if (value) return value;
    await sleep(100);
  }
  throw new Error(`等待超时：${label}`);
}

function freePort() {
  return new Promise((resolvePort, reject) => {
    const server = createServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolvePort(port));
    });
  });
}

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
};

function serveDist(dir, port) {
  const server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    let path = decodeURIComponent(url.pathname);
    if (path === "/") path = "/index.html";
    const file = join(dir, path);
    if (!existsSync(file) || !statSync(file).isFile()) {
      res.writeHead(404).end("not found");
      return;
    }
    res.writeHead(200, { "content-type": MIME[extname(file)] ?? "application/octet-stream" });
    createReadStream(file).pipe(res);
  });
  return new Promise((ok) => server.listen(port, "127.0.0.1", () => ok(server)));
}

async function main() {
  mkdirSync(OUT, { recursive: true });
  const root = join(OUT, "run");
  mkdirSync(root, { recursive: true });
  const db = join(root, "bod.db");
  const descriptor = join(root, "host.endpoint.json");
  if (existsSync(descriptor)) {
    // 旧描述文件会让「就绪」判断提前成立，读到上一轮地址。
    writeFileSync(descriptor, "");
  }

  const hostPort = await freePort();
  const webPort = await freePort();
  const origin = `http://127.0.0.1:${webPort}`;

  // 宿主不替不存在的库建 schema，CLI 也没有建库命令（所有 --db 都要求库已存在）。
  // 于是复用真窗口回归跑出来的库：它是 `SqliteStore::open` 建的，schema 与迁移记录都真。
  const source = process.env.BOD_DB;
  must(source && existsSync(source), `需要 BOD_DB 指向一个已建好的库：${source}`);
  for (const suffix of ["", "-wal", "-shm"]) {
    if (existsSync(`${source}${suffix}`)) {
      writeFileSync(`${db}${suffix}`, readFileSync(`${source}${suffix}`));
    }
  }

  const host = spawn(
    BOD,
    [
      "serve",
      "--db",
      db,
      "--descriptor",
      descriptor,
      "--listen",
      `127.0.0.1:${hostPort}`,
      "--company",
      COMPANY,
      "--allow-origin",
      origin,
    ],
    { stdio: "ignore" },
  );

  const facts = {
    // 「设备」不能留空：PM-T1 要求这一栏。取 OS 侧事实，不猜。
    device: {
      hostname: hostname(),
      platform: `${osType()} ${release()}`,
      arch: arch(),
      cpus: cpus().length,
      memoryGb: Math.round(totalmem() / 1024 ** 3),
    },
    browser: {},
    route: {},
    counters: {},
    revisions: {},
    receipt: "",
  };

  try {
    const desc = await waitFor(
      () => {
        try {
          const parsed = JSON.parse(readFileSync(descriptor, "utf8"));
          return parsed.address && parsed.handshake_token ? parsed : null;
        } catch {
          return null;
        }
      },
      30_000,
      "宿主描述文件",
    );
    const address = desc.address;
    const handshake = await fetch(`http://${address}/_bod/handshake`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ handshake_token: desc.handshake_token }),
    });
    must(handshake.status === 200, `握手失败：${handshake.status}`);
    const session = await handshake.json();
    const sessionKey = session.session_key;
    must(typeof sessionKey === "string" && sessionKey.length > 0, "握手没有会话密钥");

    const api = async (method, path, body) => {
      const response = await fetch(`http://${address}${path}`, {
        method,
        headers: {
          authorization: `Bearer ${sessionKey}`,
          ...(body === undefined ? {} : { "content-type": "application/json" }),
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      const text = await response.text();
      return { status: response.status, body: text ? JSON.parse(text) : null };
    };

    const cli = (args) =>
      new Promise((ok, fail) => {
        const child = spawn(BOD, args, { stdio: ["ignore", "pipe", "pipe"] });
        let err = "";
        child.stderr.on("data", (chunk) => (err += chunk));
        child.on("exit", (code) => (code === 0 ? ok() : fail(new Error(`${args[0]} 失败：${err}`))));
      });

    // 成员与发布操作人在真窗口夹具的 provisioning 里已经登记过（同一个本机主体）。
    // 这里不重复登记：重复 add 会以「已是成员」被拒，而那与本次留证无关。
    void cli;

    // 造一条真待决：导入 + 挂目标，但没有验收证据 → 覆盖待核实。
    const imported = await api("POST", "/api/v1/delivery-tracking/imports", {
      project_id: PROJECT,
      source: {
        connection_id: "gh-live",
        object_type: "pull-request",
        object_id: "PR-live-1",
        url: "acme/web#live",
        observed_at: "2026-12-01T00:00:00Z",
      },
      targets: [{ customer_id: "acme", environment: "prod" }],
      acceptance: "登录偶发 500",
      idempotency_key: "k-live-import-1",
    });
    must(imported.status === 200, `导入失败：${JSON.stringify(imported.body)}`);
    const trackingId = imported.body.tracking_id;
    const linked = await api("POST", `/api/v1/delivery-tracking/${trackingId}/links`, {
      source_id: imported.body.source_id,
      targets: [{ customer_id: "acme", environment: "prod" }],
      expected_version: 1,
      idempotency_key: "k-live-link-1",
    });
    must(linked.status === 200, `挂目标失败：${JSON.stringify(linked.body)}`);

    const web = await serveDist(DIST, webPort);

    // 用本机已装的 Edge：Playwright 自带的 Chromium 下载被网络挡了，而 Edge 本来就是
    // 这台机器上真实的浏览器内核（WebView2 与它同源），比临时下载的构建更贴近「实机」。
    const browser = await chromium.launch({
      channel: process.env.BOD_CHANNEL ?? "msedge",
      // 有头运行：无头模式连 `devicePixelRatio` 与真实排版都会降级，
      // 而移动视口留证要的正是「真实渲染」。
      headless: false,
    });
    const context = await browser.newContext({
      viewport: { width: 390, height: 844 },
      deviceScaleFactor: 3,
      locale: "zh-CN",
      timezoneId: "Asia/Shanghai",
    });
    const page = await context.newPage();

    // 桌面壳的两条只读命令：这里注入的是**真地址与真会话密钥**，业务读写仍走 HTTP。
    await page.addInitScript(
      ({ address: addr, key }) => {
        window.__TAURI_INTERNALS__ = {
          invoke: async (command) => {
            if (command === "connection_status") {
              return {
                address: addr,
                pid: 0,
                instance_id: "e2e-browser",
                spawned_by_desktop: true,
                close_action: "detach",
              };
            }
            if (command === "host_session") {
              return { address: addr, session_key: key };
            }
            throw new Error(`bridge command not allowed: ${command}`);
          },
        };
      },
      { address, key: sessionKey },
    );

    let listCalls = 0;
    let postCalls = 0;
    page.on("request", (request) => {
      const url = request.url();
      if (!url.includes("/api/v1/workbench/")) return;
      if (request.method() === "POST") postCalls += 1;
      else listCalls += 1;
    });

    facts.browser = await page.evaluate(() => ({
      userAgent: navigator.userAgent,
      platform: navigator.platform,
      language: navigator.language,
      devicePixelRatio: window.devicePixelRatio,
      viewport: `${window.innerWidth}x${window.innerHeight}`,
      visibility: document.visibilityState,
    }));

    await page.goto(`${origin}/#/decisions`);
    await page.locator(".decisions .decision-row").first().waitFor({ timeout: 30_000 });
    const openCalls = listCalls;
    const rows = await page.locator(".decisions .decision-row").count();
    facts.counters.firstOpen = openCalls;
    facts.route.rowsOnOpen = rows;
    facts.route.syncLabel = (await page.locator(".refresh .hint").first().innerText()).trim();
    await page.screenshot({ path: join(OUT, "01-decisions-mobile.png"), fullPage: true });

    // 切到交付物再切回：换入口会整块重建 → 一次新请求。
    await page.locator('nav.tabs button:has-text("交付物")').click();
    await page.locator(".refresh .hint").first().waitFor({ timeout: 30_000 });
    await sleep(400);
    await page.locator('nav.tabs button:has-text("待我决定")').click();
    await page.locator(".decisions .decision-row").first().waitFor({ timeout: 30_000 });
    facts.counters.afterTabCycle = listCalls - openCalls;

    // 可见性事件由**注入**驱动，不是浏览器自己发的。
    //
    // 这台机器上自动化拿不到真实的 hidden：Playwright 拉起的 Edge 两个标签页恒为
    // `visible`，CDP 的 `Page.setWebLifecycleState('frozen')` 不改 `visibilityState`，
    // 用 `connectOverCDP` 接管普通 Edge 实例同样如此；窗口最小化是唯一确定有效的办法，
    // 但本会话不允许脚本里调 Win32。
    //
    // 所以这里覆写 `document.visibilityState` 并派发 `visibilitychange`：把**组件接线**
    // （监听器、`planResync`、请求）放进真实浏览器验；而「判据是 hidden → visible」由
    // `pull.test.ts` 的四条对照用例守。两者合起来才成立，所以读数里标
    // `visibilityDriven: "injected"`，不冒充浏览器自己触发。
    const beforeHide = listCalls;
    const hiddenState = await page.evaluate(() => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "hidden",
      });
      document.dispatchEvent(new Event("visibilitychange"));
      return document.visibilityState;
    });
    await sleep(1200);
    const afterHide = listCalls;
    const visibleState = await page.evaluate(() => {
      Object.defineProperty(document, "visibilityState", {
        configurable: true,
        get: () => "visible",
      });
      document.dispatchEvent(new Event("visibilitychange"));
      return document.visibilityState;
    });
    await sleep(1500);
    const afterShow = listCalls;
    facts.route.visibilityDriven = "injected";
    facts.counters.whileHidden = afterHide - beforeHide;
    facts.counters.onReturn = afterShow - afterHide;
    facts.route.visibility = { hiddenState, visibleState };
    await page.screenshot({ path: join(OUT, "02-after-return.png"), fullPage: true });

    // 提交一条人工补证，记录操作前后的修订与回执。
    const selected = page.locator(".decisions .decision-row").first();
    await selected.click();
    const revisionLabel = (await page.locator('p.hint:has-text("当前修订")').first().innerText()).trim();
    facts.revisions.before = revisionLabel;
    await page.locator('label:has-text("备注") textarea').fill("实机留证：现场核对已通过，按验收条款补一条观察");
    // 先读一份宿主原始投影：界面能不能提交，取决于它给的 available_actions 与修订。
    const listed = await api("GET", `/api/v1/workbench/decisions?project_id=${PROJECT}`);
    facts.route.apiItem = listed.body?.items?.[0] ?? null;
    const submitButton = page.locator('button:has-text("提交决定")');
    facts.route.submitDisabled = await submitButton.isDisabled();
    const postBefore = postCalls;
    await submitButton.click();
    // 成功与失败都要留证：只等回执会把「被宿主拒了」拍成一张空白页。
    await Promise.race([
      page.locator(".receipt").first().waitFor({ timeout: 30_000 }),
      page.locator("p.error").first().waitFor({ timeout: 30_000 }),
    ]);
    facts.receipt = (await page.locator(".receipt").first().innerText().catch(() => "")).trim();
    facts.route.submitError = (await page.locator("p.error").first().innerText().catch(() => "")).trim();
    facts.counters.posts = postCalls - postBefore;
    facts.revisions.after = (
      await page.locator('p.hint:has-text("当前修订")').first().innerText()
    ).trim();
    await page.screenshot({ path: join(OUT, "03-receipt.png"), fullPage: true });

    // 关闭页面。**关着的时候宿主新增一条待决**：重开后它该出现一次，且原有条目不被重建。
    await page.close();
    const extra = await api("POST", "/api/v1/delivery-tracking/imports", {
      project_id: PROJECT,
      source: {
        connection_id: "gh-live",
        object_type: "pull-request",
        object_id: "PR-live-2",
        url: "acme/web#live-2",
        observed_at: "2026-12-02T00:00:00Z",
      },
      targets: [{ customer_id: "acme", environment: "staging" }],
      acceptance: "关页面期间新登记的缺口",
      idempotency_key: "k-live-import-2",
    });
    must(extra.status === 200, `闭页期间新增失败：${JSON.stringify(extra.body)}`);
    const newcomerTracking = extra.body.tracking_id;
    const reopened = await context.newPage();
    await reopened.addInitScript(
      ({ address: addr, key }) => {
        window.__TAURI_INTERNALS__ = {
          invoke: async (command) => {
            if (command === "connection_status") {
              return { address: addr, pid: 0, instance_id: "e2e-browser", spawned_by_desktop: true, close_action: "detach" };
            }
            if (command === "host_session") {
              return { address: addr, session_key: key };
            }
            throw new Error(`bridge command not allowed: ${command}`);
          },
        };
      },
      { address, key: sessionKey },
    );
    await reopened.goto(`${origin}/#/decisions`);
    await reopened.locator(".decisions .decision-row").first().waitFor({ timeout: 30_000 });
    facts.route.rowsOnReopen = await reopened.locator(".decisions .decision-row").count();
    const after = await api("GET", `/api/v1/workbench/decisions?project_id=${PROJECT}`);
    const ids = (after.body?.items ?? []).map((item) => item.id);
    facts.route.rowsAfterGap = ids.length;
    facts.route.idsUnique = new Set(ids).size === ids.length;
    // 标识里带的是目标 ID（哈希），不是环境名：按新跟踪项前缀认它。
    facts.route.newcomerPresent = ids.some((id) => id.startsWith(`coverage:${newcomerTracking}:`));
    await reopened.screenshot({ path: join(OUT, "04-reopen.png"), fullPage: true });

    facts.passed =
      facts.route.rowsOnReopen === facts.route.rowsOnOpen + 1 &&
      facts.route.idsUnique === true &&
      facts.route.newcomerPresent === true &&
      facts.counters.whileHidden === 0 &&
      facts.counters.onReturn === 1 &&
      facts.counters.posts === 1;
    facts.output = OUT;
    writeFileSync(join(OUT, "facts.json"), JSON.stringify(facts, null, 2));
    console.log(JSON.stringify(facts, null, 2));

    await browser.close();
    web.close();
  } finally {
    host.kill();
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});

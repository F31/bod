<script setup lang="ts">
/**
 * 「执行节点」页：生成配对码、批准/拒绝待配对节点、裁定意图、给节点排任务。
 *
 * 所有调用走 `postControl`/`getControl`：控制面只认宿主会话密钥，不能拿产品主体令牌
 * 冒充。页面不显示设备令牌、运行令牌或上传凭据；批准后设备令牌由节点轮询取走。
 *
 * 没有自动刷新：配对码、待批列表与意图都是人主动核对的动作，定时重拉会把
 * 「刚看到的那一条」换掉而不告诉用户。
 */
import { computed, onMounted, reactive, ref } from "vue";

import { describeError } from "../api.js";
import type { HostClient } from "../api.js";
import {
  buildAssignment,
  describeIntent,
  describePairing,
  intentDecisionBody,
  parseProjectIds,
} from "../nodeops.js";
import type { AssignmentForm, IntentView, PairingView } from "../nodeops.js";

const props = defineProps<{ client: HostClient }>();

const busy = ref(false);
const error = ref("");
const notice = ref("");

const pairingCode = ref("");
const pairingExpires = ref("");
const pairingProjects = ref("");
const pairingRole = ref("executor");
const pairings = ref<PairingView[]>([]);

const intents = ref<IntentView[]>([]);
const intentRun = ref("");
const allowMinutes = ref(5);

const form = reactive<AssignmentForm>({
  projectId: "",
  adapterId: "",
  workPackageId: "",
  workPackageRevision: "1",
  baseRevision: "",
  pathHint: "",
  instructions: "",
  isolation: "process",
  allowedPaths: "",
  allowedActions: "file.write terminal.exec",
});

const queued = ref("");

const pairingLines = computed(() => pairings.value.map(describePairing));
const intentLines = computed(() => intents.value.map(describeIntent));

async function run(task: () => Promise<void>) {
  busy.value = true;
  error.value = "";
  notice.value = "";
  try {
    await task();
  } catch (err) {
    error.value = describeError(err);
  } finally {
    busy.value = false;
  }
}

async function loadPairings() {
  await run(async () => {
    const value = await props.client.getControl<{ items: PairingView[] }>(
      "/_bod/node/pairings",
    );
    pairings.value = value.items ?? [];
    notice.value = pairings.value.length === 0 ? "没有待批准节点" : "已读取待批准节点";
  });
}

async function mintCode() {
  await run(async () => {
    const value = await props.client.postControl<{ code: string; expires_at: string }>(
      "/_bod/node/pairing-codes",
      { max_attempts: 5, expires_in_ms: 600_000 },
    );
    pairingCode.value = value.code;
    pairingExpires.value = value.expires_at;
    notice.value = "配对码只显示这一次；请让节点在本机终端输入，不要发到聊天或命令行参数";
  });
}

async function approve(row: PairingView) {
  const projects = parseProjectIds(pairingProjects.value);
  if (projects.length === 0) {
    error.value = "批准前必须填写至少一个项目标识；空集合会让节点无法领取";
    return;
  }
  await run(async () => {
    await props.client.postControl(
      `/_bod/node/pairings/${encodeURIComponent(row.request_id)}/approve`,
      { project_ids: projects, role: pairingRole.value.trim() || "executor" },
    );
    notice.value = `已批准 ${row.node_id}；设备令牌等节点轮询取走`;
    await loadPairings();
  });
}

async function reject(row: PairingView) {
  await run(async () => {
    await props.client.postControl(
      `/_bod/node/pairings/${encodeURIComponent(row.request_id)}/reject`,
      { reason: "rejected by workbench operator" },
    );
    notice.value = `已拒绝 ${row.node_id}`;
    await loadPairings();
  });
}

async function loadIntents() {
  const runId = intentRun.value.trim();
  const path = runId
    ? `/_bod/node/intents?run_id=${encodeURIComponent(runId)}`
    : "/_bod/node/intents";
  await run(async () => {
    const value = await props.client.getControl<{ items: IntentView[] }>(path);
    intents.value = value.items ?? [];
    notice.value = intents.value.length === 0 ? "没有意图" : "已读取意图";
  });
}

async function decide(row: IntentView, decision: "allow" | "deny") {
  await run(async () => {
    const body = intentDecisionBody(decision, allowMinutes.value, Date.now());
    await props.client.postControl(
      `/_bod/node/intents/${encodeURIComponent(row.intent_id)}/decide`,
      body,
    );
    notice.value = `${decision === "allow" ? "已允许" : "已拒绝"} ${row.intent_id}`;
    await loadIntents();
  });
}

async function enqueue() {
  const built = buildAssignment(form);
  if (!built.ok) {
    error.value = built.error;
    return;
  }
  await run(async () => {
    const value = await props.client.postControl<{ assignment_id: string; run_id: string }>(
      "/_bod/node/assignments",
      built.value,
    );
    queued.value = `${value.assignment_id} · ${value.run_id}`;
    notice.value = "任务已入队；节点下一次 Claim 才能取到";
  });
}

onMounted(async () => {
  await loadPairings();
  await loadIntents();
});
</script>

<template>
  <section class="stack">
    <article class="card">
      <h2>1 · 配对码</h2>
      <p class="hint">
        配对码只经宿主响应显示一次，节点应在自己的终端用标准输入读取。不要把码发到聊天、
        不要写进命令行参数，也不要让它出现在 shell 历史里。
      </p>
      <button type="button" :disabled="busy" @click="mintCode">生成配对码</button>
      <p v-if="pairingCode" class="receipt mono" id="pairing-code">
        {{ pairingCode }} <span class="hint">到期 {{ pairingExpires }}</span>
      </p>
    </article>

    <article class="card">
      <h2>2 · 待批准节点</h2>
      <p class="hint">
        批准前核对公钥指纹与机器。项目授权与角色分开记录；没有填写项目时不能批准。
      </p>
      <div class="grid">
        <label>
          授权项目（逗号/空格分隔）
          <input v-model="pairingProjects" type="text" placeholder="proj-demo, proj-other" />
        </label>
        <label>
          角色
          <input v-model="pairingRole" type="text" placeholder="executor" />
        </label>
      </div>
      <button type="button" :disabled="busy" @click="loadPairings">刷新待批列表</button>
      <ul v-if="pairings.length > 0" class="reconciliation">
        <li v-for="row in pairings" :key="row.request_id">
          <span class="mono">{{ row.request_id }} · {{ describePairing(row) }}</span>
          <button type="button" class="ghost" :disabled="busy" @click="approve(row)">批准</button>
          <button type="button" class="ghost" :disabled="busy" @click="reject(row)">拒绝</button>
        </li>
      </ul>
      <p v-else class="hint">{{ pairingLines.length === 0 ? "没有待批准节点" : "" }}</p>
    </article>

    <article class="card">
      <h2>3 · 意图裁定</h2>
      <p class="hint">
        允许裁定必须带到期时间；到期后节点按本地超时拒绝。节点只对 `request_digest`
        一致的当前请求使用裁定，宿主不会替它套用到别的动作。
      </p>
      <div class="grid">
        <label>
          运行过滤（可空）
          <input v-model="intentRun" type="text" placeholder="run-..." />
        </label>
        <label>
          允许有效分钟数
          <input v-model.number="allowMinutes" type="number" min="1" max="1440" />
        </label>
      </div>
      <button type="button" :disabled="busy" @click="loadIntents">刷新意图</button>
      <ul v-if="intents.length > 0" class="reconciliation">
        <li v-for="row in intents" :key="row.intent_id">
          <span class="mono">{{ describeIntent(row) }}</span>
          <button
            v-if="row.state === 'pending'"
            type="button"
            class="ghost"
            :disabled="busy"
            @click="decide(row, 'allow')"
          >
            允许
          </button>
          <button
            v-if="row.state === 'pending'"
            type="button"
            class="ghost"
            :disabled="busy"
            @click="decide(row, 'deny')"
          >
            拒绝
          </button>
        </li>
      </ul>
      <p v-else class="hint">{{ intentLines.length === 0 ? "没有意图" : "" }}</p>
    </article>

    <article class="card">
      <h2>4 · 给节点排任务</h2>
      <p class="hint">
        入队只写宿主队列；节点必须自己 Claim。任务内容会进上下文包 manifest 的
        `instructions` 字段，节点不能从界面拿到别的权限。
      </p>
      <div class="grid">
        <label>
          项目
          <input v-model="form.projectId" type="text" placeholder="proj-demo" />
        </label>
        <label>
          适配器
          <input v-model="form.adapterId" type="text" placeholder="workbuddy-acp" />
        </label>
        <label>
          工作包
          <input v-model="form.workPackageId" type="text" placeholder="wp-1" />
        </label>
        <label>
          工作包修订
          <input v-model="form.workPackageRevision" type="number" min="0" />
        </label>
        <label>
          基线 revision
          <input v-model="form.baseRevision" type="text" placeholder="HEAD 或提交 SHA" />
        </label>
        <label>
          路径提示（可空）
          <input v-model="form.pathHint" type="text" placeholder="svc/api" />
        </label>
        <label>
          隔离级别
          <input v-model="form.isolation" type="text" placeholder="process" />
        </label>
        <label>
          允许路径前缀（换行/逗号分隔）
          <input v-model="form.allowedPaths" type="text" placeholder="svc/**,docs/**" />
        </label>
        <label>
          允许动作（空格/逗号分隔）
          <input v-model="form.allowedActions" type="text" placeholder="file.write terminal.exec" />
        </label>
      </div>
      <label>
        任务说明（进上下文包）
        <textarea v-model="form.instructions" rows="3" placeholder="给执行智能体的任务说明" />
      </label>
      <button type="button" :disabled="busy" @click="enqueue">入队</button>
      <p v-if="queued" class="receipt mono">已入队 {{ queued }}</p>
    </article>

    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <p v-if="notice" class="notice" role="status">{{ notice }}</p>
  </section>
</template>

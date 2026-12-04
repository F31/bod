/**
 * 待决卡的读法与画法。
 *
 * 两组断言：
 * 1. 纯逻辑——首行动词、三个元信息、五段展开各写什么，缺事实时写「未知」；
 * 2. DOM——把**屏幕真正挂的那个组件**用 SSR 渲染成 HTML，断言文字确实落在页面上。
 *    只断言 HTML 字符串也有它的边界（没有交互、没有浏览器），所以这里只钉「说了什么」，
 *    不假装覆盖了点击。
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import { h } from "vue";
import { renderToString } from "vue/server-renderer";

import {
  cardVerb,
  decisionCard,
  defaultAction,
  groupNotes,
  splitByNeed,
} from "./card.js";
import { DecisionCard } from "./cardview.js";
import type { DecisionItem, DecisionKind } from "./generated/api.js";

function coverage(overrides: Partial<DecisionItem> = {}): DecisionItem {
  return {
    id: "coverage:t-1:target-1",
    kind: "coverage",
    project_id: "project-1",
    subject: "customer-a/prod",
    summary: "验收证据缺失",
    blocking_actor: "owner-1",
    required_decision: "补齐观察或验收证据后重新判定覆盖",
    available_actions: ["observe"],
    expected_revision: "7",
    tracking_id: "t-1",
    customer_id: "customer-a",
    environment: "prod",
    revision: "rev-9",
    ...overrides,
  };
}

function question(overrides: Partial<DecisionItem> = {}): DecisionItem {
  return {
    id: "question:q-1",
    kind: "question",
    project_id: "project-1",
    subject: "q-1",
    summary: "待澄清",
    blocking_actor: "unassigned",
    required_decision: "答复澄清问题后继续",
    available_actions: [],
    expected_revision: "",
    ...overrides,
  };
}

function sendBlocked(overrides: Partial<DecisionItem> = {}): DecisionItem {
  return {
    id: "send-blocked:intent-3",
    kind: "send-blocked",
    project_id: "project-1",
    subject: "intent-3",
    summary: "阻断原因：缺少客户签收",
    blocking_actor: "releaser-1",
    required_decision: "按阻断原因补证或重装草稿后再发",
    available_actions: ["observe", "draft"],
    expected_revision: "12",
    revision: "rev-4",
    ...overrides,
  };
}

test("首行动词只认能在本屏受理的动作", () => {
  assert.equal(cardVerb(coverage()), "补证观察");
  assert.equal(cardVerb(sendBlocked()), "补证观察");
  assert.equal(cardVerb(question()), "等待答复");
  // 动作码都不在本屏受理时，用宿主给的动作名，而不是自己改写成「补证观察」。
  assert.equal(
    cardVerb(coverage({ available_actions: ["draft"] })),
    "重装草稿",
  );
  // 未知类别、未知动作码：两个兜底都不编业务含义。
  assert.equal(
    cardVerb(
      question({
        kind: "mystery" as DecisionKind,
        available_actions: ["weird"],
      }),
    ),
    "weird",
  );
  assert.equal(
    cardVerb(question({ kind: "mystery" as DecisionKind })),
    "等待处理",
  );
});

test("首行是动词加对象，没有目标时退回宿主给的标识", () => {
  const withTarget = decisionCard(coverage(), { othersNeedMe: 0 });
  assert.equal(withTarget.firstLine, "补证观察 · customer-a/prod");
  const withoutTarget = decisionCard(sendBlocked(), { othersNeedMe: 0 });
  assert.equal(withoutTarget.firstLine, "补证观察 · intent-3");
  const emptySubject = decisionCard(question({ subject: "  " }), {
    othersNeedMe: 0,
  });
  assert.equal(emptySubject.object, "（对象未知）");
  assert.ok(emptySubject.firstLine.endsWith("（对象未知）"));
});

test("三个元信息：等待者、影响目标、提交修订", () => {
  const card = decisionCard(coverage(), { othersNeedMe: 0 });
  assert.deepEqual(
    card.meta.map((item) => [item.label, item.text, item.unknown]),
    [
      ["等待者", "owner-1", false],
      ["影响目标", "customer-a/prod", false],
      ["提交修订", "7", false],
    ],
  );

  const bare = decisionCard(question(), { othersNeedMe: 0 });
  assert.deepEqual(
    bare.meta.map((item) => [item.label, item.unknown]),
    [
      ["等待者", true],
      ["影响目标", true],
      ["提交修订", true],
    ],
  );
  assert.equal(bare.meta[0]?.text, "未指派");
});

test("默认动作一定取自宿主列出的动作，不自己造", () => {
  assert.equal(defaultAction(coverage())?.code, "observe");
  assert.equal(defaultAction(sendBlocked())?.code, "observe");
  assert.equal(defaultAction(question()), null);
  // 只有不能在本屏提交的动作时，默认动作也是它（首行照实说，不冒充可提交）。
  const draftOnly = coverage({ available_actions: ["draft"] });
  assert.equal(defaultAction(draftOnly)?.code, "draft");
  assert.equal(defaultAction(draftOnly)?.here, false);
  for (const item of [coverage(), sendBlocked(), draftOnly]) {
    const picked = defaultAction(item);
    assert.ok(picked === null || item.available_actions.includes(picked.code));
  }
});

test("五段展开按固定顺序给出：证据 / 有效期 / 其他选项 / 授权来源 / 可继续的工作", () => {
  const card = decisionCard(coverage(), { othersNeedMe: 2 });
  assert.deepEqual(
    card.sections.map((section) => section.key),
    ["evidence", "validity", "options", "authority", "meanwhile"],
  );
  assert.deepEqual(
    card.sections.map((section) => section.title),
    [
      "证据",
      "有效期",
      "其他选项",
      "授权来源",
      "可继续的工作",
    ],
  );
});

test("缺事实时写未知，而不是写成一个正常结论", () => {
  const card = decisionCard(
    coverage({ revision: null, summary: "  " }),
    { othersNeedMe: 0 },
  );
  const evidence = card.sections.find((section) => section.key === "evidence");
  assert.ok(evidence);
  assert.deepEqual(
    evidence.lines.map((line) => line.unknown),
    [true, true, true],
  );

  const validity = card.sections.find((section) => section.key === "validity");
  assert.ok(validity);
  assert.equal(validity.lines[0]?.unknown, true);
  assert.match(validity.lines[0]?.text ?? "", /有效期未知/);

  // 有修订时那一行是结论，不是未知。
  const full = decisionCard(coverage(), { othersNeedMe: 0 });
  const fullEvidence = full.sections.find((section) => section.key === "evidence");
  assert.deepEqual(
    fullEvidence?.lines.map((line) => line.unknown),
    [false, false, true],
  );
});

test("其他选项列出默认动作之外的码，并写明在不在这里受理", () => {
  const card = decisionCard(sendBlocked(), { othersNeedMe: 0 });
  const options = card.sections.find((section) => section.key === "options");
  assert.ok(options);
  assert.equal(options.lines.length, 1);
  assert.match(options.lines[0]?.text ?? "", /重装草稿（draft）/);
  assert.match(options.lines[0]?.text ?? "", /不在本屏受理/);

  const single = decisionCard(coverage(), { othersNeedMe: 0 });
  const singleOptions = single.sections.find((section) => section.key === "options");
  assert.match(singleOptions?.lines[0]?.text ?? "", /没有其它可选动作/);

  const none = decisionCard(question(), { othersNeedMe: 0 });
  const noneOptions = none.sections.find((section) => section.key === "options");
  assert.equal(noneOptions?.lines[0]?.unknown, true);
});

test("授权来源只说宿主怎么放行，不说「你被授权了」", () => {
  const card = decisionCard(coverage(), { othersNeedMe: 0 });
  const authority = card.sections.find((section) => section.key === "authority");
  assert.ok(authority);
  assert.match(authority.lines[0]?.text ?? "", /宿主按当前授权过滤/);
  assert.equal(authority.lines[1]?.text, "本屏可提交：observe");

  const readOnly = decisionCard(question(), { othersNeedMe: 0 });
  const readOnlyAuthority = readOnly.sections.find(
    (section) => section.key === "authority",
  );
  assert.equal(readOnlyAuthority?.lines[1]?.unknown, true);
});

test("可继续的工作按同屏条数说话，不承诺并行", () => {
  const card = decisionCard(coverage(), { othersNeedMe: 3 });
  const meanwhile = card.sections.find((section) => section.key === "meanwhile");
  assert.match(meanwhile?.lines[0]?.text ?? "", /本屏另有 3 条需要你动手/);

  const alone = decisionCard(coverage(), { othersNeedMe: 0 });
  const aloneMeanwhile = alone.sections.find(
    (section) => section.key === "meanwhile",
  );
  assert.match(aloneMeanwhile?.lines[0]?.text ?? "", /没有其它需要你动手/);
  // 负数不是「更多工作」：夹到 0，不把脏输入渲染成承诺。
  const negative = decisionCard(coverage(), { othersNeedMe: -2 });
  const negativeMeanwhile = negative.sections.find(
    (section) => section.key === "meanwhile",
  );
  assert.match(negativeMeanwhile?.lines[0]?.text ?? "", /没有其它需要你动手/);
});

test("只读条目给出处理人，可动条目没有这句", () => {
  assert.equal(decisionCard(coverage(), { othersNeedMe: 0 }).readOnlyNote, null);
  const readonly = decisionCard(question(), { othersNeedMe: 0 });
  assert.ok(readonly.readOnlyNote);
  assert.match(readonly.readOnlyNote, /等 未指派 处理/);
  assert.match(readonly.readOnlyNote, /界面不判定权限/);

  const owned = decisionCard(
    question({ blocking_actor: "owner-1", available_actions: [] }),
    { othersNeedMe: 0 },
  );
  assert.match(owned.readOnlyNote ?? "", /等 owner-1 处理/);
});

test("首屏只收需要你动手的条目，其余退到第二组并保留处理人", () => {
  const split = splitByNeed([
    coverage(),
    sendBlocked(),
    question(),
    coverage({ id: "coverage:t-2:target-2", available_actions: [] }),
  ]);
  assert.deepEqual(
    split.needsMe.map((item) => item.id),
    ["coverage:t-1:target-1", "send-blocked:intent-3"],
  );
  assert.deepEqual(
    split.waitingOnOthers.map((item) => item.id),
    ["question:q-1", "coverage:t-2:target-2"],
  );

  assert.equal(groupNotes(2, 2).primary, "需要你动手（2 条）");
  assert.match(groupNotes(2, 2).secondary, /另有 2 条不在本屏受理/);
  assert.equal(groupNotes(0, 3).primary, "首屏没有需要你动手的待决");
  assert.equal(groupNotes(1, 0).secondary, "");
});

test("DOM：展开态把首行、元信息与五段都渲染出来", async () => {
  const card = decisionCard(coverage(), { othersNeedMe: 2 });
  const html = await renderToString(
    h(DecisionCard, { view: card, initialExpanded: true }),
  );

  assert.match(html, /data-decision-id="coverage:t-1:target-1"/);
  assert.match(html, /补证观察 · customer-a\/prod/);
  assert.match(html, /data-meta="等待者"[^>]*>等待者 owner-1</);
  assert.match(html, /data-meta="影响目标"[^>]*>影响目标 customer-a\/prod</);
  assert.match(html, /data-meta="提交修订"[^>]*>提交修订 7</);
  for (const key of [
    "evidence",
    "validity",
    "options",
    "authority",
    "meanwhile",
  ]) {
    assert.match(html, new RegExp(`data-section="${key}"`));
  }
  assert.match(html, /为什么需要我/);
  assert.match(html, /aria-expanded="true"/);
  // 没有只读说明的可动条目，页面上不该出现那句等待。
  assert.doesNotMatch(html, /data-role="read-only"/);
});

test("DOM：未知结论在页面上带 unknown 标记，不长得像结论", async () => {
  const html = await renderToString(
    h(DecisionCard, {
      view: decisionCard(question({ revision: null }), { othersNeedMe: 0 }),
      initialExpanded: true,
    }),
  );
  assert.match(html, /data-section="validity"/);
  assert.match(html, /class="unknown" data-unknown="true"/);
  assert.match(html, /有效期未知（列表未给出到期时间）/);
  assert.match(html, /证据修订未知（宿主未给）/);
});

test("DOM：只读条目渲染处理人，且不冒充有可提交动作", async () => {
  const html = await renderToString(
    h(DecisionCard, {
      view: decisionCard(question({ blocking_actor: "owner-7" }), {
        othersNeedMe: 0,
      }),
      initialExpanded: true,
    }),
  );
  assert.match(html, /data-role="read-only"/);
  assert.match(html, /等 owner-7 处理/);
  assert.match(html, /本屏可提交：无/);
  assert.doesNotMatch(html, /本屏可提交：observe/);
});

test("DOM：收起态不渲染五段，只留一句展开入口", async () => {
  const html = await renderToString(
    h(DecisionCard, { view: decisionCard(coverage(), { othersNeedMe: 0 }) }),
  );
  assert.doesNotMatch(html, /data-role="why"/);
  assert.doesNotMatch(html, /data-section="evidence"/);
  assert.match(html, /aria-expanded="false"/);
  assert.match(html, />为什么需要我</);
});

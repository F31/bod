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
  proofScope,
  splitByNeed,
} from "./card.js";
import { DecisionCard } from "./cardview.js";
import type {
  DecisionItem,
  DecisionKind,
  TimelineNode,
} from "./generated/api.js";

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
    disposition: "manual",
    timeline: [],
    // 3.1 前置：待决条目现在必带上下文引用；夹具默认「查过、没有」。
    context_refs: { state: "absent" },
    timeline_headline: "待裁定，接续未开始",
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
    disposition: "manual",
    timeline: [],
    // 3.1 前置：待决条目现在必带上下文引用；夹具默认「查过、没有」。
    context_refs: { state: "absent" },
    timeline_headline: "待裁定，接续未开始",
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
    disposition: "manual",
    timeline: [],
    // 3.1 前置：待决条目现在必带上下文引用；夹具默认「查过、没有」。
    context_refs: { state: "absent" },
    timeline_headline: "待裁定，接续未开始",
    ...overrides,
  };
}

function sendUnknown(overrides: Partial<DecisionItem> = {}): DecisionItem {
  return {
    id: "send-unknown:intent-9",
    kind: "send-unknown",
    project_id: "project-1",
    subject: "intent-9",
    summary: "待对账",
    blocking_actor: "releaser-1",
    required_decision: "核对上传结果",
    available_actions: [],
    expected_revision: "15",
    revision: "rev-4",
    disposition: "reconcile",
    timeline: [],
    // 3.1 前置：待决条目现在必带上下文引用；夹具默认「查过、没有」。
    context_refs: { state: "absent" },
    timeline_headline: "待裁定，接续未开始",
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

test("七段展开按固定顺序给出：怎么处理 / 证据 / 有效期 / 其他选项 / 授权来源 / 可继续的工作 / 进度时间线", () => {
  const card = decisionCard(coverage(), { othersNeedMe: 2 });
  assert.deepEqual(
    card.sections.map((section) => section.key),
    [
      "disposition",
      "evidence",
      "validity",
      "options",
      "authority",
      "meanwhile",
      "timeline",
    ],
  );
  assert.deepEqual(
    card.sections.map((section) => section.title),
    [
      "怎么处理：人工裁定（分列）",
      "证据",
      "有效期",
      "其他选项",
      "授权来源",
      "可继续的工作",
      "进度时间线",
    ],
  );
});

test("人工裁定把动作按补资料 / 批准动作 / 签署目标分列，空列也说出来", () => {
  const card = decisionCard(sendBlocked(), { othersNeedMe: 0 });
  const section = card.sections.find((s) => s.key === "disposition");
  assert.ok(section);
  assert.equal(section.title, "怎么处理：人工裁定（分列）");
  assert.deepEqual(
    section.lines.map((line) => line.text),
    [
      "补资料：补证观察（本屏可提交）",
      "批准动作：重装草稿（在交办页）",
      "签署目标：这一条不需要",
    ],
  );

  // 三列都返回：空列写「这一条不需要」，而不是消失。消失会让人以为这一类
  // 不存在，而事实是「这条不要求它」。
  const bare = decisionCard(question(), { othersNeedMe: 0 });
  const bareSection = bare.sections.find((s) => s.key === "disposition");
  assert.equal(bareSection?.lines.length, 3);
  assert.ok(bareSection?.lines.every((line) => /这一条不需要/.test(line.text)));
});

test("待决对账：重发从选项里消失，首屏也不收它", () => {
  // 宿主即使列了 send，界面也不摆出来——「隐藏直接重发」改的是选项集合本身，
  // 只写一句「不建议重发」而按钮还在，点下去就是第二次外发。
  const withSend = sendUnknown({ available_actions: ["send", "observe"] });
  const card = decisionCard(withSend, { othersNeedMe: 0 });
  assert.equal(card.blocksResend, true);
  const options = card.sections.find((s) => s.key === "options");
  assert.ok(options);
  assert.ok(
    options.lines.every((line) => !/重新提交/.test(line.text)),
    `重发不得出现在选项里：${options.lines.map((line) => line.text).join(" | ")}`,
  );
  assert.equal(defaultAction(withSend)?.code, "observe", "剩下的动作照旧可选");

  const section = card.sections.find((s) => s.key === "disposition");
  assert.equal(section?.title, "怎么处理：待决对账");
  assert.ok(section?.lines.some((line) => /结果待核对/.test(line.text)));
  assert.ok(section?.lines.some((line) => /不提供直接重发/.test(line.text)));

  // 只有 send 一条时，重发消失后这一条不再进首屏——但它不消失，退到第二组。
  const sendOnly = sendUnknown({ available_actions: ["send"] });
  assert.equal(defaultAction(sendOnly), null);
  const split = splitByNeed([sendOnly]);
  assert.deepEqual(
    split.needsMe.map((item) => item.id),
    [],
  );
  assert.deepEqual(
    split.waitingOnOthers.map((item) => item.id),
    ["send-unknown:intent-9"],
  );
});

test("自动决定只报「已裁定」，策略与结果缺事实时写未知", () => {
  const card = decisionCard(coverage({ disposition: "auto-decided" }), {
    othersNeedMe: 0,
  });
  const section = card.sections.find((s) => s.key === "disposition");
  assert.equal(section?.title, "怎么处理：自动决定");
  assert.equal(
    section?.lines[0]?.text,
    "宿主已按策略自动裁定，不需要你在本屏决定",
  );
  assert.equal(section?.lines[0]?.unknown, false);
  assert.match(section?.lines[1]?.text ?? "", /策略与裁定结果未知/);
  assert.equal(section?.lines[1]?.unknown, true);
  assert.equal(card.disposition, "自动决定");
});

test("自动补证只说「确认来源可用」，受限来源的细节不在卡上出现", () => {
  const card = decisionCard(coverage({ disposition: "auto-evidence" }), {
    othersNeedMe: 0,
  });
  const section = card.sections.find((s) => s.key === "disposition");
  assert.equal(section?.title, "怎么处理：自动补证");
  assert.equal(
    section?.lines[0]?.text,
    "宿主已自动核对来源，你只需确认来源是否可用",
  );
  assert.match(section?.lines[1]?.text ?? "", /受限来源不展示名称、地址与时间/);
  assert.equal(section?.lines[1]?.unknown, true);
});

test("宿主没给处置类别时写未知，不按待决类型反推", () => {
  const card = decisionCard(coverage({ disposition: null }), { othersNeedMe: 0 });
  const section = card.sections.find((s) => s.key === "disposition");
  assert.equal(section?.title, "怎么处理");
  assert.equal(section?.lines[0]?.unknown, true);
  assert.match(section?.lines[0]?.text ?? "", /处置类别未知/);
  assert.equal(card.disposition, "处置类别未知");
  assert.equal(card.blocksResend, false);

  // 不认识的码既不是「人工裁定」，也不是「对账」：猜一个就等于替宿主声称它做过处置。
  const weird = decisionCard(coverage({ disposition: "semi-auto" }), {
    othersNeedMe: 0,
  });
  assert.equal(weird.disposition, "处置类别未知");
  assert.equal(weird.blocksResend, false);
});

test("DOM：人工裁定三列与「不提供直接重发」都落在页面上", async () => {
  const manual = await renderToString(
    h(DecisionCard, {
      view: decisionCard(sendBlocked(), { othersNeedMe: 0 }),
      initialExpanded: true,
    }),
  );
  assert.match(manual, /data-section="disposition"/);
  assert.match(manual, /补资料：补证观察（本屏可提交）/);
  assert.match(manual, /批准动作：重装草稿（在交办页）/);
  assert.match(manual, /签署目标：这一条不需要/);

  const reconcile = await renderToString(
    h(DecisionCard, {
      view: decisionCard(sendUnknown({ available_actions: ["send"] }), {
        othersNeedMe: 0,
      }),
      initialExpanded: true,
    }),
  );
  assert.match(reconcile, /怎么处理：待决对账/);
  assert.match(reconcile, /界面不提供直接重发/);
  // 重发按钮不在页面上：宿主列了 send，但这一条的结果还没着落。
  assert.doesNotMatch(reconcile, /重新提交/);
});

test("缺事实时写未知，而不是写成一个正常结论", () => {
  const card = decisionCard(
    coverage({ revision: null, summary: "  " }),
    { othersNeedMe: 0 },
  );
  const evidence = card.sections.find((section) => section.key === "evidence");
  assert.ok(evidence);
  // 前三行是未知；第四行是「上下文引用：未登记」——宿主查过、确实没有，
  // 这是已知事实，不该标成未知（把「确定没有」写成「不知道」也是一种说错话）。
  assert.deepEqual(
    evidence.lines.map((line) => line.unknown),
    [true, true, true, false],
  );
  assert.match(evidence.lines[3]?.text ?? "", /未登记（宿主查过，这条没有）/);

  const validity = card.sections.find((section) => section.key === "validity");
  assert.ok(validity);
  assert.equal(validity.lines[0]?.unknown, true);
  assert.match(validity.lines[0]?.text ?? "", /有效期未知/);

  // 有修订时那一行是结论，不是未知。
  const full = decisionCard(coverage(), { othersNeedMe: 0 });
  const fullEvidence = full.sections.find((section) => section.key === "evidence");
  assert.deepEqual(
    fullEvidence?.lines.map((line) => line.unknown),
    [false, false, true, false],
  );
});

test("上下文引用三态分开说：未登记不是未知，读不懂必须报降级", () => {
  const absent = decisionCard(coverage(), { othersNeedMe: 0 }).sections.find(
    (section) => section.key === "evidence",
  );
  assert.match(
    absent?.lines[3]?.text ?? "",
    /上下文引用：未登记（宿主查过，这条没有）/,
  );
  assert.equal(absent?.lines[3]?.unknown, false);

  const present = decisionCard(
    coverage({
      context_refs: {
        state: "present",
        schema_version: 1,
        decision_ref: "dec-1",
        mandate_ref: "mandate-9",
        source_event_id: "evt-7",
        milestone: "ms-3",
      },
    }),
    { othersNeedMe: 0 },
  ).sections.find((section) => section.key === "evidence");
  const text = present?.lines[3]?.text ?? "";
  assert.equal(present?.lines[3]?.unknown, false);
  // 逐项列出有值的那些；没给的项不占位，免得读者以为「给了空值」。
  assert.match(text, /决定 dec-1/);
  assert.match(text, /委任 mandate-9/);
  assert.match(text, /源事件 evt-7/);
  assert.match(text, /里程碑 ms-3/);
  assert.doesNotMatch(text, /会话/);

  const future = decisionCard(
    coverage({ context_refs: { state: "unsupported", schema_version: 2 } }),
    { othersNeedMe: 0 },
  ).sections.find((section) => section.key === "evidence");
  assert.equal(future?.lines[3]?.unknown, true);
  assert.match(future?.lines[3]?.text ?? "", /版本 2 本版本读不懂/);
  assert.match(future?.lines[3]?.text ?? "", /已降级/);
});

test("反证：旧宿主不带 context_refs 键时写未知，不写成「没有」", () => {
  // 运行时可能收到不带这个键的旧响应：把「没给」显示成「查过没有」是替宿主下结论。
  const legacy = coverage();
  delete (legacy as { context_refs?: unknown }).context_refs;
  const evidence = decisionCard(legacy, { othersNeedMe: 0 }).sections.find(
    (section) => section.key === "evidence",
  );
  assert.equal(evidence?.lines[3]?.unknown, true);
  assert.match(evidence?.lines[3]?.text ?? "", /上下文引用未知（宿主未给）/);
  assert.doesNotMatch(evidence?.lines[3]?.text ?? "", /未登记/);
});

function node(
  id: string,
  title: string,
  state: string,
  scope: string,
): TimelineNode {
  return {
    id,
    title,
    state,
    at: "2026-12-06T01:00:00Z",
    source: "宿主待决队列",
    scope,
    detail: `证据：${id}`,
  };
}

test("证明范围取时间线里最后一条已证实节点的 scope，不往前回落", () => {
  const item = coverage({
    timeline: [
      node(
        "registered",
        "问题已登记",
        "confirmed",
        "只证明这条待决已登记在宿主，不证明已有人答复",
      ),
      node(
        "resolved",
        "答复已裁定",
        "confirmed",
        "只证明宿主受理了这条决定，不证明对端已收到或已执行",
      ),
      node("delivered", "已送达", "pending", "只证明对端回执存在，不证明内容已被执行"),
    ],
  });
  const evidence = decisionCard(item, { othersNeedMe: 0 }).sections.find(
    (section) => section.key === "evidence",
  );
  const proof = evidence?.lines[2];
  assert.equal(proof?.unknown, false);
  assert.match(proof?.text ?? "", /证明范围（至「答复已裁定」）/);
  assert.match(proof?.text ?? "", /不证明对端已收到或已执行/);
  // 更早那一格的说法不能出现在这一行里。
  assert.doesNotMatch(proof?.text ?? "", /不证明已有人答复/);
});

test("反证：最后一格有结论但范围是空串时，不拿更早一格的范围顶上", () => {
  const item = coverage({
    timeline: [
      node("registered", "问题已登记", "confirmed", "只证明这条待决已登记在宿主"),
      node("resolved", "答复已裁定", "confirmed", "  "),
    ],
  });
  const proof = proofScope(item.timeline);
  assert.deepEqual(proof, { title: "答复已裁定", scope: "" });
  const evidence = decisionCard(item, { othersNeedMe: 0 }).sections.find(
    (section) => section.key === "evidence",
  );
  const line = evidence?.lines[2];
  assert.equal(line?.unknown, true);
  assert.match(line?.text ?? "", /证明范围未知（「答复已裁定」未给出范围）/);
  assert.doesNotMatch(line?.text ?? "", /只证明这条待决已登记在宿主/);
});

test("terminated 不算已证实：终止格不能给当前范围背书", () => {
  const item = coverage({
    timeline: [
      node("registered", "问题已登记", "confirmed", "只证明这条待决已登记在宿主"),
      node("resolved", "答复已裁定", "terminated", "只证明宿主受理了这条决定"),
      node("delivered", "已送达", "terminated", "只证明对端回执存在"),
    ],
  });
  const proof = proofScope(item.timeline);
  assert.deepEqual(proof, {
    title: "问题已登记",
    scope: "只证明这条待决已登记在宿主",
  });
});

test("一格都没证实时证明范围写未知，不编造", () => {
  assert.equal(proofScope([]), null);
  assert.equal(proofScope(undefined), null);
  const item = coverage({
    timeline: [
      node("registered", "问题已登记", "pending", "只证明这条待决已登记在宿主"),
    ],
  });
  assert.equal(proofScope(item.timeline), null);
  const line = decisionCard(item, { othersNeedMe: 0 }).sections
    .find((section) => section.key === "evidence")
    ?.lines[2];
  assert.equal(line?.unknown, true);
  assert.match(line?.text ?? "", /证明范围未知（时间线里没有已证实的节点）/);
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
    "disposition",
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
  assert.match(html, /有效期未知（宿主没有给出待决到期时间；本切片没有这条事实源）/);
  assert.match(html, /证据修订未知（宿主未给）/);
  // 3.1 前置：上下文引用也要真渲染出来；夹具是「查过、没有」，不带 unknown 标记。
  assert.match(html, /上下文引用：未登记（宿主查过，这条没有）/);
  // 夹具的时间线是空的：证明范围跟着未知，且不写成「列表没给」——
  // 列表给了（每格都有 scope），是这里没有已证实的节点。
  assert.match(html, /证明范围未知（时间线里没有已证实的节点）/);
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

const timelineFixture = (): TimelineNode[] => [
  {
    id: "issue-registered",
    title: "问题已登记",
    state: "confirmed",
    at: "2026-12-05T09:00:00Z",
    source: "宿主待决队列",
    scope: "只证明这条待决已登记在宿主，不证明已有人答复",
    detail: "待决 coverage:t-1:target-1",
  },
  {
    id: "decision-resolved",
    title: "答复已裁定",
    state: "confirmed",
    at: "2026-12-05T09:01:00Z",
    source: "宿主受理的人工补证",
    scope: "只证明宿主受理了这次补证，不证明对端已收到或已执行",
    detail: "证据：rev-1",
  },
  {
    id: "delivered",
    title: "已送达",
    state: "pending",
    at: "",
    source: "",
    scope: "只证明对端回执存在，不证明内容已被执行",
    detail: "只有宿主受理，没有对端送达回执；不把受理写成送达",
  },
  {
    id: "execution-resumed",
    title: "执行已接续",
    state: "pending",
    at: "",
    source: "",
    scope: "只证明观察到后续动作，不证明结果已核验",
    detail: "尚未观察到执行接续（缺节点显示待确认）",
  },
  {
    id: "result-verified",
    title: "结果已核验",
    state: "pending",
    at: "",
    source: "",
    scope: "只证明这条目标有核验结论，不代替客户验收",
    detail: "结果核验未知（没有可核对的结论）",
  },
];

test("五节点时间线按节点事实写，缺证据的格子不写成成功", () => {
  const view = decisionCard(
    coverage({
      timeline: timelineFixture(),
      timeline_headline: "已答复，接续待确认",
    }),
    { othersNeedMe: 0 },
  );
  assert.equal(view.timelineHeadline, "已答复，接续待确认");
  const section = view.sections.find((part) => part.key === "timeline");
  assert.ok(section, "五节点必须真的出现在展开段里");
  assert.equal(section.lines.length, 5);
  assert.deepEqual(
    section.lines.map((line) => line.nodeId),
    [
      "issue-registered",
      "decision-resolved",
      "delivered",
      "execution-resumed",
      "result-verified",
    ],
  );
  assert.deepEqual(
    section.lines.map((line) => line.unknown),
    [false, false, true, true, true],
  );
  assert.match(section.lines[2]?.text ?? "", /不把受理写成送达/);
  assert.match(section.lines[2]?.text ?? "", /时间：未知/);
});

test("DOM：只读端看到「已答复，接续待确认」和五个节点状态", async () => {
  const html = await renderToString(
    h(DecisionCard, {
      view: decisionCard(
        coverage({
          available_actions: [],
          timeline: timelineFixture(),
          timeline_headline: "已答复，接续待确认",
        }),
        { othersNeedMe: 0 },
      ),
      initialExpanded: true,
    }),
  );
  assert.match(html, /data-role="timeline-headline"/);
  assert.match(html, /已答复，接续待确认/);
  assert.match(html, /data-section="timeline"/);
  assert.match(html, /data-node-id="decision-resolved" data-node-state="confirmed"/);
  assert.match(html, /data-node-id="delivered" data-node-state="pending"/);
  assert.match(html, /不把受理写成送达/);
  assert.match(html, /结果核验未知/);
});

test("反证：宿主没给时间线时界面说未知，不按待决类型猜进度", () => {
  const view = decisionCard(coverage({ timeline_headline: "" }), { othersNeedMe: 0 });
  assert.match(view.timelineHeadline, /时间线未知/);
  const section = view.sections.find((part) => part.key === "timeline");
  assert.equal(section?.lines.length, 1);
  assert.match(section?.lines[0]?.text ?? "", /不按待决类型推测进度/);
  assert.equal(section?.lines[0]?.unknown, true);
});

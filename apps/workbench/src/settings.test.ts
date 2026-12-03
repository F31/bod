import assert from "node:assert/strict";
import test from "node:test";

import { h } from "vue";
import { renderToString } from "vue/server-renderer";

import type { DiagnosticPreview } from "./generated/api.js";
import {
  FORBIDDEN_LABELS,
  previewLines,
  renderedText,
  SettingsScreen,
} from "./settings.js";

const preview: DiagnosticPreview = {
  analytics_enabled: false,
  destination: "diag.example.test",
  fields: ["category", "component", "outcome", "duration_ms"],
  possible_user_materials: "无：白名单外字段不进入请求体",
  business_audit: "业务审计是本机业务账本，记录决定与回执，不随诊断上传；本预览不展示其内容。",
  black_box_boundary:
    "第三方执行端与外部 Agent 的内部网络行为不在宿主观测范围内；本页只说明由 bod 主动发起且已配置目的地的请求。未取得发布包级抓包读数前，不宣称零外联。",
  outbound_state: "预览只读：查看本页不会上传，也不会改动判定或设置。",
};

test("设置页渲染后端预览的全部字段", async () => {
  const html = await renderToString(h(SettingsScreen, { preview }));
  assert.match(html, /数据与连接/);
  for (const line of previewLines(preview)) {
    assert.ok(html.includes(line.label), `页面缺标签 ${line.label}`);
    assert.ok(html.includes(line.value), `页面缺值 ${line.value}`);
  }
  for (const field of preview.fields) {
    assert.ok(html.includes(field), `页面缺请求字段 ${field}`);
  }
});

test("预览、辅助文本与 DOM 都不含无权字段", async () => {
  const html = (await renderToString(h(SettingsScreen, { preview }))).toLowerCase();
  const text = renderedText(preview).toLowerCase();
  for (const label of FORBIDDEN_LABELS) {
    const needle = label.toLowerCase();
    assert.ok(!html.includes(needle), `DOM 泄露 ${label}`);
    assert.ok(!text.includes(needle), `辅助文本泄露 ${label}`);
  }
});

test("洁净安装的空目的地如实显示为不外发", async () => {
  const clean: DiagnosticPreview = { ...preview, destination: "", analytics_enabled: false };
  const html = await renderToString(h(SettingsScreen, { preview: clean }));
  assert.match(html, /未配置（不外发）/);
  assert.match(html, /关闭（洁净安装默认）/);
  assert.ok(!html.includes("已开启"));
});

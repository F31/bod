/**
 * 受限来源的三处读法（页面行 / 辅助文本 / 通知正文）。
 *
 * 宿主已经裁过一遍（`restricted=true`、`source="restricted"`、`observed_at=""`），
 * 这里断的是**界面没有再把它说回来**：不说类别、不说时间，全受限时连条数都不说。
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  RESTRICTED_EVIDENCE_TEXT,
  describeEvidenceStamp,
  evidenceNotice,
  evidenceSummary,
} from "./evidence.js";
import type { EvidenceStamp } from "./generated/api.js";

function open(): EvidenceStamp {
  return {
    revision: "rev-1",
    source: "connector",
    content_kind: "execution-report",
    observed_at: "2026-11-20T00:00:00Z",
  };
}

function restricted(): EvidenceStamp {
  return {
    revision: "rev-2",
    source: "restricted",
    observed_at: "",
    restricted: true,
  };
}

test("未受限的证据写出类别与时间", () => {
  const line = describeEvidenceStamp(open());
  assert.equal(line.restricted, false);
  assert.equal(line.unknown, false);
  assert.match(line.text, /rev-1/);
  assert.match(line.text, /来源 connector/);
  assert.match(line.text, /内容 执行端报告/);
  assert.match(line.text, /2026-11-20T00:00:00Z/);
});

test("受限证据只留修订号，类别与时间一个字都不出现", () => {
  const line = describeEvidenceStamp(restricted());
  assert.equal(line.restricted, true);
  assert.match(line.text, /rev-2/, "结论要靠修订对上证据");
  assert.ok(line.text.includes(RESTRICTED_EVIDENCE_TEXT));
  assert.doesNotMatch(line.text, /connector|manual|internal/);
  assert.doesNotMatch(line.text, /执行端报告|测试结果|客户环境观测|客户签收/);
  assert.doesNotMatch(line.text, /2026-|\d{2}:\d{2}/, "时间一点都不给");
});

test("缺省内容语义显示未分类，不从来源推断", () => {
  const line = describeEvidenceStamp({
    revision: "rev-3",
    source: "manual",
    observed_at: "2026-11-20T00:00:00Z",
  });
  assert.match(line.text, /内容 未分类/);
  assert.doesNotMatch(line.text, /执行端报告|测试结果|客户环境观测|客户签收/);
});

test("证据戳缺字段时是未知，不是「正常」", () => {
  const line = describeEvidenceStamp({
    revision: "",
    source: "",
    observed_at: "",
  });
  assert.equal(line.unknown, true);
  assert.equal(line.restricted, false);
  assert.match(line.text, /未知/);
});

test("辅助文本：全受限时不写条数", () => {
  const text = evidenceSummary([restricted(), restricted()]);
  assert.match(text, /不向当前主体披露/);
  assert.doesNotMatch(text, /\d/, "条数本身也是来源信息");
  assert.doesNotMatch(text, /connector|restricted/);
});

test("辅助文本：混合时只报条数与受限条数，不报细节", () => {
  const text = evidenceSummary([open(), restricted()]);
  assert.match(text, /共 2 条/);
  assert.match(text, /其中 1 条/);
  assert.doesNotMatch(text, /connector/);
  assert.doesNotMatch(text, /2026-/);
});

test("辅助文本：没有证据时不说「没问题」", () => {
  const text = evidenceSummary([]);
  assert.match(text, /还没有证据记录/);
  assert.match(text, /不等于/);
});

test("通知正文同样不给受限来源任何细节", () => {
  assert.equal(evidenceNotice([]), "证据：暂无");
  const allRestricted = evidenceNotice([restricted()]);
  assert.doesNotMatch(allRestricted, /\d/);
  assert.doesNotMatch(allRestricted, /connector|restricted/);
  assert.match(allRestricted, /不披露/);

  const mixed = evidenceNotice([open(), restricted()]);
  assert.match(mixed, /2 条/);
  assert.match(mixed, /1 条来源受限/);
  assert.doesNotMatch(mixed, /connector/);
});

/**
 * 设置页「数据与连接」的只读预览视图（切片 1 / 1.3）。
 *
 * 组件放在 .ts 而不是 .vue 里，是为了让 node --test 能用 Vue 的 SSR 渲染出
 * 真实 DOM 字符串做断言：无权字段不能出现在页面、辅助文本或通知里这件事，
 * 靠读模板源码是证明不了的。
 *
 * 预览只展示宿主返回的内容，不提供上传按钮；看一眼不应该产生外发。
 */
import { defineComponent, h, type PropType } from "vue";

import type { HostClient } from "./api.js";
import type { DiagnosticPreview } from "./generated/api.js";
import { MaterialConsole } from "./material.js";

export interface PreviewLine {
  readonly label: string;
  readonly value: string;
}

/** 与后端 `diagnostic_preview::FORBIDDEN_FIELDS` 同口径的自检名单。 */
export const FORBIDDEN_LABELS: readonly string[] = [
  "主体",
  "凭据",
  "账号",
  "口令",
  "token",
  "password",
  "username",
  "文件路径",
  "启动参数",
];

/** 页面行的唯一来源。后端字段一个不少，权限外字段一个不添。 */
export function previewLines(preview: DiagnosticPreview): readonly PreviewLine[] {
  return [
    {
      label: "产品统计",
      value: preview.analytics_enabled ? "已开启" : "关闭（洁净安装默认）",
    },
    { label: "诊断目的地", value: preview.destination || "未配置（不外发）" },
    { label: "请求字段", value: preview.fields.join("、") || "无" },
    { label: "可能包含的用户材料", value: preview.possible_user_materials },
    { label: "业务审计", value: preview.business_audit },
    { label: "黑盒外联边界", value: preview.black_box_boundary },
    { label: "外发状态", value: preview.outbound_state },
  ];
}

/** 供测试与辅助文本自检的纯文本；DOM 断言之外再留一层无泄露检查。 */
export function renderedText(preview: DiagnosticPreview): string {
  return previewLines(preview)
    .map((line) => `${line.label}：${line.value}`)
    .join("\n");
}

export const SettingsScreen = defineComponent({
  name: "SettingsScreen",
  props: {
    preview: { type: Object as PropType<DiagnosticPreview>, required: true },
    /** 可为空：离线时入口仍显示，但所有请求按钮禁用，不假装能处置。 */
    client: { type: Object as PropType<HostClient | null>, default: null },
  },
  setup(props) {
    return () =>
      h("section", { class: "card settings" }, [
        h("h2", null, "数据与连接"),
        h(
          "dl",
          { class: "settings-rows" },
          previewLines(props.preview).flatMap((line) => [
            h("dt", { key: `${line.label}-term` }, line.label),
            h("dd", { key: `${line.label}-value` }, line.value),
          ]),
        ),
        h(MaterialConsole, { client: props.client }),
      ]);
  },
});

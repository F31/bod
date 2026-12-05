/**
 * 待决卡的画法。
 *
 * 用渲染函数而不是 SFC，只为一个理由：出口要求「DOM 断言」，而 SFC 在 `node --test`
 * 里没有编译器。这里的组件就是屏幕真正挂上去的那一个，测试用 SSR 把它渲染成 HTML
 * 再断言，断的不是另一份复制品。
 *
 * 组件本身不做判断：`view` 由 `card.ts` 算好，这里只决定哪一个字符落在哪个标签里。
 */

import { defineComponent, h, ref } from "vue";
import type { PropType } from "vue";

import type { DecisionCardView } from "./card.js";

export const DecisionCard = defineComponent({
  name: "DecisionCard",
  props: {
    view: {
      type: Object as PropType<DecisionCardView>,
      required: true,
    },
    selected: {
      type: Boolean,
      default: false,
    },
    /**
     * 初值只给测试用：SSR 里点不出展开，没有它就只能断言收起态。
     * 生产调用不传，永远是收起。
     */
    initialExpanded: {
      type: Boolean,
      default: false,
    },
  },
  emits: ["select"],
  setup(props, { emit }) {
    const open = ref(props.initialExpanded);
    return () => {
      const view = props.view;
      const children = [
        h(
          "button",
          {
            type: "button",
            class: ["decision-row", { active: props.selected }],
            "data-role": "select",
            onClick: () => emit("select"),
          },
          [
            h("span", { class: "badge" }, view.kind),
            // 首行的标记挂在这一段上：外面那层按钮还包着徽标，读 `textContent` 会把
            // 徽标一起读进去，「首行是不是动词 · 对象」就验不准了。
            h(
              "span",
              { class: "first-line", "data-role": "first-line" },
              view.firstLine,
            ),
          ],
        ),
        h(
          "p",
          { class: "meta" },
          view.meta.map((item) =>
            h(
              "span",
              {
                key: item.label,
                class: ["meta-item", { unknown: item.unknown }],
                "data-meta": item.label,
              },
              `${item.label} ${item.text}`,
            ),
          ),
        ),
        h(
          "p",
          { class: "hint", "data-role": "timeline-headline" },
          view.timelineHeadline,
        ),
        view.readOnlyNote === null
          ? null
          : h(
              "p",
              { class: "hint", "data-role": "read-only" },
              view.readOnlyNote,
            ),
        h(
          "button",
          {
            type: "button",
            class: "why-toggle",
            "data-role": "why-toggle",
            "aria-expanded": open.value ? "true" : "false",
            onClick: () => {
              open.value = !open.value;
            },
          },
          open.value ? "收起「为什么需要我」" : "为什么需要我",
        ),
        open.value
          ? h(
              "div",
              { class: "why", "data-role": "why" },
              view.sections.map((section) =>
                h(
                  "section",
                  { key: section.key, "data-section": section.key },
                  [
                    h("h3", null, section.title),
                    h(
                      "ul",
                      null,
                      section.lines.map((line, index) =>
                        h(
                          "li",
                          {
                            key: index,
                            class: line.unknown ? "unknown" : null,
                            "data-unknown": line.unknown ? "true" : null,
                            "data-node-id": line.nodeId ?? null,
                            "data-node-state": line.nodeState ?? null,
                          },
                          line.text,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            )
          : null,
      ];
      return h(
        "article",
        {
          // 不挂全局 `.card`：这张卡是列表里的一行，外面已经有卡片了。
          class: ["decision-card", props.selected ? "selected" : ""],
          "data-decision-id": view.id,
        },
        children,
      );
    };
  },
});

// @ts-check
/// <reference path="./overlay.d.ts" />
// 图标矢量表、版本对比及通用纯工具函数

import { t as tr } from "../i18n.js";
import { formatAction } from "../renderers.js";

/** @type {Record<string, Array<[string, Record<string, string>]>>} */
export const ICON_PATHS = {
  shield: [
    ["path", { d: "M12 3l7 3v5c0 4.5-3 8.4-7 10-4-1.6-7-5.5-7-10V6l7-3Z" }],
    ["path", { d: "M9.2 12.2l1.9 1.9 3.8-4.1" }],
  ],
  bolt: [["path", { d: "M13 2L4.5 13.5h6L9.5 22 19.5 10.5h-6L13 2Z" }]],
  cloud: [
    ["path", { d: "M7.5 18.5h9.5a4 4 0 0 0 .8-7.9A5.5 5.5 0 0 0 7.2 9.2 3.8 3.8 0 0 0 7.5 18.5Z" }],
  ],
  alert: [
    ["path", { d: "M12 3.5L21 19.5H3L12 3.5Z" }],
    ["path", { d: "M12 10v4.2" }],
    ["circle", { cx: "12", cy: "16.8", r: "0.75", fill: "currentColor", stroke: "none" }],
  ],
  clock: [
    ["circle", { cx: "12", cy: "12", r: "8.5" }],
    ["path", { d: "M12 7.5V12l3 2" }],
  ],
  sliders: [
    ["path", { d: "M4 7h10M18 7h2M4 17h4M12 17h8" }],
    ["circle", { cx: "16", cy: "7", r: "2" }],
    ["circle", { cx: "10", cy: "17", r: "2" }],
  ],
  close: [["path", { d: "M6.5 6.5l11 11M17.5 6.5l-11 11" }]],
  minus: [["path", { d: "M6 12h12" }]],
  chevLeft: [["path", { d: "M14.5 6.5L9 12l5.5 5.5" }]],
  chevRight: [["path", { d: "M9.5 6.5L15 12l-5.5 5.5" }]],
  edit: [
    ["path", { d: "M12 20h8" }],
    ["path", { d: "M16.5 4.5a2.1 2.1 0 0 1 3 3L8.5 18.5l-4 1 1-4 11-11Z" }],
  ],
  trash: [
    ["path", { d: "M4.5 7h15M9.5 7V5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2" }],
    ["path", { d: "M7 7l.8 11.5a1.5 1.5 0 0 0 1.5 1.5h5.4a1.5 1.5 0 0 0 1.5-1.5L17 7" }],
  ],
  terminal: [
    ["rect", { x: "3.5", y: "5", width: "17", height: "14", rx: "2.5" }],
    ["path", { d: "M7.5 10l2.8 2.5-2.8 2.5M12.5 15h4" }],
  ],
  power: [
    ["path", { d: "M12 3.5v7.5" }],
    ["path", { d: "M7.2 6.8a7 7 0 1 0 9.6 0" }],
  ],
  spark: [
    [
      "path",
      {
        d: "M12 2.5C12.7 7.8 16.2 11.3 21.5 12C16.2 12.7 12.7 16.2 12 21.5C11.3 16.2 7.8 12.7 2.5 12C7.8 11.3 11.3 7.8 12 2.5Z",
        fill: "currentColor",
        stroke: "none",
      },
    ],
  ],
  plus: [["path", { d: "M12 5v14M5 12h14" }]],
  check: [["path", { d: "M5 12.5l4.5 4.5L19 7.5" }]],
  plug: [
    ["path", { d: "M12 22v-5" }],
    ["path", { d: "M9 8V2" }],
    ["path", { d: "M15 8V2" }],
    ["path", { d: "M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z" }],
  ],
  folder: [
    ["path", { d: "M3.5 7.5a2 2 0 0 1 2-2h4.2l1.8 2H18.5a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-9Z" }],
  ],
  message: [
    ["path", { d: "M21 12a8 8 0 0 1-11.6 7.1L4 20.5l1.4-4.9A8 8 0 1 1 21 12Z" }],
  ],
  key: [
    ["circle", { cx: "7.5", cy: "15.5", r: "4.5" }],
    ["path", { d: "M10.8 12.2L20 3M16.5 6.5l2.5 2.5M14 9l2 2" }],
  ],
};

/**
 * 创建内联 SVG 图标元素。
 * @param {string} name
 * @param {number} [size]
 * @param {string} [extraClass]
 * @returns {SVGElement}
 */
export function svgIcon(name, size = 14, extraClass = "") {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "1.85");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  if (extraClass) svg.setAttribute("class", extraClass);
  for (const [tag, attrs] of ICON_PATHS[name] ?? []) {
    const n = document.createElementNS(ns, tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    svg.append(n);
  }
  return svg;
}

/**
 * 按工具动作类型映射到图标名称。
 * @param {string} action
 * @returns {string}
 */
export function actionIconName(action) {
  if (!action) return "terminal";
  if (action === "delete" || action === "delete_file") return "trash";
  if (action === "power" || action === "shutdown_pc" || action === "suspend_pc") return "power";
  if (
    action === "write" ||
    action === "write_file" ||
    action === "write_project_files" ||
    action === "apply_patch" ||
    action === "patch_project_files"
  ) {
    return "edit";
  }
  return "terminal";
}

/**
 * 比较语义化版本号。
 * @param {string} a
 * @param {string} b
 * @returns {number}
 */
export function compareReleaseVersions(a, b) {
  /** @param {string} raw */
  const parse = (raw) => {
    const cleaned = String(raw ?? "").trim().replace(/^v/i, "");
    const m = cleaned.match(/^(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:-([0-9A-Za-z.-]+))?/);
    if (!m) return null;
    return {
      major: Number(m[1] || 0),
      minor: Number(m[2] || 0),
      patch: Number(m[3] || 0),
      pre: m[4] || "",
    };
  };
  const pa = parse(a);
  const pb = parse(b);
  if (!pa || !pb) return 0;
  for (const key of /** @type {const} */ (["major", "minor", "patch"])) {
    if (pa[key] !== pb[key]) return pa[key] > pb[key] ? 1 : -1;
  }
  if (!pa.pre && !pb.pre) return 0;
  if (!pa.pre) return 1;
  if (!pb.pre) return -1;
  return pa.pre === pb.pre ? 0 : pa.pre > pb.pre ? 1 : -1;
}

/**
 * 统计 diff 增删行数。
 * @param {string} diffText
 * @returns {{ total: number, add: number, del: number }}
 */
export function summarizeDiff(diffText) {
  const lines = diffText.split("\n");
  let add = 0;
  let del = 0;
  for (const l of lines) {
    if (l.startsWith("+") && !l.startsWith("+++")) add += 1;
    else if (l.startsWith("-") && !l.startsWith("---")) del += 1;
  }
  return { total: lines.length, add, del };
}

/**
 * 判断节点是否为可编辑输入元素。
 * @param {unknown} node
 * @returns {boolean}
 */
export function isEditableElement(node) {
  if (!node || !(node instanceof HTMLElement)) return false;
  const tag = node.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (node.isContentEditable) return true;
  return false;
}

/**
 * 判断矩形区域是否在视口内可见。
 * @param {DOMRect | { width: number, height: number, bottom: number, top: number, right: number, left: number } | null | undefined} rect
 * @param {number} [minW]
 * @param {number} [minH]
 * @returns {boolean}
 */
export function isVisibleRect(rect, minW = 24, minH = 16) {
  return Boolean(
    rect &&
      rect.width >= minW &&
      rect.height >= minH &&
      rect.bottom > 0 &&
      rect.top < window.innerHeight &&
      rect.right > 0 &&
      rect.left < window.innerWidth
  );
}

/**
 * 提取按钮的规范化可读文本。
 * @param {EventTarget | Node | Element | null | undefined} node
 * @returns {string}
 */
export function buttonCleanText(node) {
  if (!node) return "";
  const elNode = /** @type {DomNodeLike} */ (node);
  const raw = (elNode.innerText || elNode.textContent || "").replace(/\s+/g, " ").trim();
  if (raw) return raw;
  return (elNode.getAttribute?.("aria-label") || "").trim();
}

/**
 * 判断当前路由是否位于 Gemini 首页。
 * @param {string} [pathname]
 * @returns {boolean}
 */
export function isHomeUrlPath(pathname = location.pathname || "/") {
  return /^\/(?:u\/\d+\/)?(?:app\/?)?$/.test(pathname);
}

/**
 * 检测系统是否开启减弱动画偏好。
 * @returns {boolean}
 */
export function prefersReducedMotion() {
  try {
    return Boolean(globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
  } catch {
    return false;
  }
}

/**
 * 格式化实时运行胶囊展示文本。
 * @param {string} action
 * @param {string} [summary]
 * @returns {string}
 */
export function formatLiveCallLabel(action, summary = "") {
  const base = action ? formatAction(action) : tr("overlay.mcpCalling");
  const clean = String(summary || "").replace(/\s+/g, " ").trim();
  if (!clean) return base;
  if (clean === base || clean === action) return base;
  if (action && clean.startsWith(`${action} · `)) {
    const tail = clean.slice(action.length + 3).trim();
    return tail ? `${base} · ${tail}` : base;
  }
  if (clean.startsWith(`${base} · `)) return clean;
  return `${base} · ${clean}`;
}

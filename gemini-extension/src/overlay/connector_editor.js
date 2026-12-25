// @ts-check
/// <reference path="./overlay.d.ts" />
// Gemini @ 连接器菜单识别、富文本编辑器选区操作、会话凭证填入与一键激活/停用引擎

import { t as tr } from "../i18n.js";

export const BUILTIN_GEMINI_APPS = new Set([
  "google keep",
  "google tasks",
  "google drive",
  "google 云端硬盘",
  "google calendar",
  "google 日历",
  "google contacts",
  "contacts",
  "联系人",
  "google photos",
  "google 相册",
  "gemini notebook",
  "notebook",
  "gmail",
  "google docs",
  "google 文档",
  "google sheets",
  "google 表格",
  "google slides",
  "google 幻灯片",
  "google workspace",
  "workspace",
  "google maps",
  "google 地图",
  "google flights",
  "google 机票",
  "google hotels",
  "google 酒店",
  "youtube",
  "youtube music",
  "verify ai",
  "spotify",
  "whatsapp",
  "messages",
  "phone",
  "utilities",
  "openstax",
  "github",
]);

/** @param {unknown} value */
export function normalizeConnectorName(value) {
  return String(value ?? "")
    .replace(/[\u200b-\u200d\ufeff]/g, "")
    .replace(/^@+/, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** @param {unknown} text */
function isSkillFooterText(text) {
  const s = String(text ?? "").trim().toLowerCase();
  return /^查看所有\s*skill/.test(s) || /^view all\s*skills?/.test(s) || /^see all\s*skills?/.test(s);
}

/** @param {unknown} text */
function isAppFooterText(text) {
  const s = String(text ?? "").trim().toLowerCase();
  return (
    /^查看所有关联应用/.test(s) ||
    /^查看所有应用/.test(s) ||
    /^view all\s*(connected\s*)?(apps|extensions)/.test(s) ||
    /^manage\s*(connected\s*)?(apps|extensions)/.test(s)
  );
}

const NON_CONNECTOR_MENU_RE =
  /^(?:上传文件|上传图片|上传照片|从云端硬盘添加|从\s*google\s*云端硬盘添加|添加文件|导入代码|拍照|截图|upload\s+files?|upload\s+(?:image|photo)s?|add\s+from\s+(?:google\s+)?drive|import\s+code|take\s+photo|attach\s+files?)(?:[\s.,，。:：]|$)/i;

/** @param {unknown} text */
export function isNonConnectorMenuText(text) {
  return NON_CONNECTOR_MENU_RE.test(String(text ?? "").trim());
}

/**
 * 解析 Gemini `@` 菜单单条候选。
 * @param {DomNodeLike | null | undefined} elNode
 */
export function parseMentionMenuItem(elNode) {
  if (!elNode) return null;
  const aria = (elNode.getAttribute?.("aria-label") || "").trim();
  const rawInner = (elNode.innerText ?? elNode.textContent ?? "").trim();
  const rawText = rawInner || aria;
  if (!rawText) return null;

  const isSkillFooter = isSkillFooterText(rawText) || isSkillFooterText(aria);
  const isAppFooter = isAppFooterText(rawText) || isAppFooterText(aria);

  let titleText = "";
  const titleNode = elNode.querySelector?.(
    '[class*="title"], [class*="name"], [data-test-id*="title"], [data-test-id*="name"], strong, h3, h4'
  );
  if (titleNode) {
    titleText = normalizeConnectorName(titleNode.textContent || "");
  }
  if (!titleText) {
    const firstLine =
      (rawInner || aria)
        .split(/\r?\n/)
        .map((/** @type {string} */ l) => l.trim())
        .find(Boolean) || "";
    const commaIdx = firstLine.search(/[,，]/);
    titleText = normalizeConnectorName(commaIdx > 0 ? firstLine.slice(0, commaIdx) : firstLine);
  }
  if (!titleText) return null;

  return {
    el: elNode,
    name: titleText,
    rawText,
    isSkillFooter,
    isAppFooter,
    isFooterNav: isSkillFooter || isAppFooter,
  };
}

/** @param {DomNodeLike | null | undefined} elNode */
function isElementVisibleForMention(elNode) {
  if (!elNode || !elNode.isConnected) return false;
  if (elNode.closest?.("[data-lingohub-host]")) return false;
  if (elNode.getAttribute?.("aria-hidden") === "true" || elNode.hidden) return false;
  const rect = elNode.getBoundingClientRect?.();
  if (rect && (rect.width === 0 || rect.height === 0)) {
    const style = typeof getComputedStyle === "function" ? getComputedStyle(/** @type {Element} */ (elNode)) : null;
    if (style && (style.display === "none" || style.visibility === "hidden")) return false;
    if (
      typeof window !== "undefined" &&
      window.innerWidth > 0 &&
      rect.width === 0 &&
      rect.height === 0 &&
      !elNode.hasAttribute?.("data-gb-test-visible")
    ) {
      return false;
    }
  }
  return true;
}

/**
 * @param {DomNodeLike | null | undefined} root
 * @param {string} selector
 * @returns {Element[]}
 */
function querySelectorAllDeep(root, selector) {
  /** @type {Element[]} */
  const out = [];
  /** @param {DomNodeLike | null | undefined} node */
  const visit = (node) => {
    if (!node || typeof node.querySelectorAll !== "function") return;
    for (const found of node.querySelectorAll(selector)) {
      out.push(found);
    }
    for (const child of node.querySelectorAll("*")) {
      if (child.shadowRoot && !child.hasAttribute?.("data-lingohub-host")) {
        visit(child.shadowRoot);
      }
    }
  };
  visit(root);
  return out;
}

/**
 * 从当前文档提取 `@` 菜单中的连接器与应用候选项。
 * @param {Document} doc
 * @param {{ excludeNodes?: Set<Element> | null }} [options]
 */
export function extractConnectorMenuCandidates(doc, { excludeNodes = null } = {}) {
  /** @param {Element} node */
  const filterNode = (node) => (!excludeNodes || !excludeNodes.has(node)) && isElementVisibleForMention(node);
  let rawNodes = [...doc.querySelectorAll('[role="menuitem"], [role="option"]')].filter(filterNode);
  if (rawNodes.length === 0) {
    rawNodes = querySelectorAllDeep(doc, '[role="menuitem"], [role="option"]').filter(filterNode);
  }
  const parsed = rawNodes
    .map(parseMentionMenuItem)
    .filter((p) => p && !isNonConnectorMenuText(p.name) && !isNonConnectorMenuText(p.rawText));
  if (parsed.length === 0) {
    return { all: [], apps: [], customApps: [], skills: [] };
  }

  const skillFooterIdx = parsed.findIndex((p) => p && p.isSkillFooter);
  const appFooterIdx = parsed.findIndex((p) => p && p.isAppFooter);

  const items = [];
  for (let i = 0; i < parsed.length; i++) {
    const p = parsed[i];
    if (!p || p.isFooterNav) continue;
    let section = "app";
    if (skillFooterIdx >= 0 && i < skillFooterIdx) {
      section = "skill";
    } else if (appFooterIdx >= 0 && i > appFooterIdx) {
      section = "other";
    }
    items.push({ ...p, section });
  }

  const apps = items.filter((it) => it.section === "app");
  const skills = items.filter((it) => it.section === "skill");
  const customApps = apps.filter((it) => !BUILTIN_GEMINI_APPS.has(it.name.toLowerCase()));
  return { all: items, apps, customApps, skills };
}

/**
 * 查找当前激活输入区域内的富文本编辑器或 textarea。
 * @param {Document} doc
 * @param {Element | null} [pillEl]
 * @returns {ComposerEditor | null}
 */
export function findComposerEditor(doc, pillEl = null) {
  const selectors = [
    '[contenteditable="true"][role="textbox"]',
    'rich-textarea [contenteditable="true"]',
    '[contenteditable="true"]',
    "textarea",
  ];
  const scopes = pillEl && pillEl.isConnected ? [pillEl, doc] : [doc];
  for (const scope of scopes) {
    for (const sel of selectors) {
      for (const candidate of scope.querySelectorAll(sel)) {
        if (candidate.closest?.("[data-lingohub-host]")) continue;
        const aria = (candidate.getAttribute?.("aria-label") || "").toLowerCase();
        if (aria.includes("搜索") || aria.includes("search")) continue;
        const rect = candidate.getBoundingClientRect?.();
        if (rect && rect.width === 0 && rect.height === 0 && !candidate.hasAttribute?.("data-gb-test-visible")) {
          continue;
        }
        return candidate;
      }
    }
  }
  return null;
}

/**
 * 判断编辑器中是否已包含指定名称的 `@` 连接器芯片。
 * @param {ComposerEditor | null | undefined} editor
 * @param {string} name
 * @returns {boolean}
 */
export function hasConnectorMentionInEditor(editor, name) {
  const norm = normalizeConnectorName(name).toLowerCase();
  if (!editor || !norm) return false;
  const raw =
    editor.tagName === "TEXTAREA" || editor.tagName === "INPUT"
      ? String(editor.value ?? "")
      : String(editor.textContent ?? "");
  const lower = raw.toLowerCase();
  if (lower.includes(`\ufeff${norm}\ufeff`)) return true;
  const chipNodes = editor.querySelectorAll?.(
    '[contenteditable="false"], [class*="mention"], [class*="chip"], [data-mention], [data-extension-name]'
  );
  if (chipNodes) {
    for (const chip of chipNodes) {
      const chipText = normalizeConnectorName(chip.textContent || chip.getAttribute?.("data-extension-name") || "").toLowerCase();
      if (chipText === norm) return true;
    }
  }
  return false;
}

/** @param {ComposerEditor | null | undefined} editor */
export function getEditorPlainText(editor) {
  if (!editor) return "";
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") return String(editor.value ?? "");
  return String(editor.textContent ?? "");
}

/**
 * @param {string} type
 * @param {string} key
 * @param {string} code
 * @param {boolean} [shiftKey]
 */
function makeKeyEvent(type, key, code, shiftKey = false) {
  const Ctor = typeof globalThis.KeyboardEvent === "function" ? globalThis.KeyboardEvent : globalThis.Event;
  if (!Ctor) return null;
  try {
    return new Ctor(type, {
      key,
      code,
      shiftKey,
      bubbles: true,
      cancelable: true,
      composed: true,
    });
  } catch {
    return new Event(type, { bubbles: true, cancelable: true });
  }
}

/**
 * @param {string} type
 * @param {string} inputType
 * @param {string | null} data
 */
function makeInputEvent(type, inputType, data) {
  const Ctor = typeof globalThis.InputEvent === "function" ? globalThis.InputEvent : globalThis.Event;
  if (!Ctor) return null;
  try {
    return new Ctor(type, {
      inputType,
      data,
      bubbles: true,
      cancelable: type === "beforeinput",
      composed: true,
    });
  } catch {
    return new Event(type, { bubbles: true });
  }
}

/** @param {ComposerEditor | null | undefined} editor */
function findFirstEditableBlock(editor) {
  let target = editor;
  const children = editor?.children;
  if (children && children.length > 0) {
    const first = children[0];
    const tag = first?.tagName?.toLowerCase();
    if (tag === "p" || tag === "div") target = first;
  }
  return target;
}

/** @param {ComposerEditor | null | undefined} editor */
function findLastEditableBlock(editor) {
  let target = editor;
  const children = editor?.children;
  if (children && children.length > 0) {
    const last = children[children.length - 1];
    const tag = last?.tagName?.toLowerCase();
    if (tag === "p" || tag === "div") target = last;
  }
  return target;
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 * @param {number} [offset]
 */
function moveCaretToStart(editor, doc, offset = 0) {
  if (!editor) return;
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const len = String(editor.value ?? "").length;
    const pos = Math.max(0, Math.min(offset, len));
    try {
      editor.setSelectionRange?.(pos, pos);
    } catch {}
    return;
  }
  const sel = globalThis.getSelection?.() || doc.defaultView?.getSelection?.();
  if (!sel || typeof doc.createRange !== "function") return;
  const range = doc.createRange();
  const block = findFirstEditableBlock(editor) || editor;
  const firstChild = block.firstChild;
  if (firstChild && firstChild.nodeType === 3) {
    const len = String(firstChild.nodeValue || "").length;
    range.setStart(firstChild, Math.max(0, Math.min(offset, len)));
  } else {
    range.setStart(block, 0);
  }
  range.collapse(true);
  sel.removeAllRanges();
  sel.addRange(range);
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 */
function moveCaretToEnd(editor, doc) {
  if (!editor) return;
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const len = String(editor.value ?? "").length;
    try {
      editor.setSelectionRange?.(len, len);
    } catch {}
    return;
  }
  const sel = globalThis.getSelection?.() || doc.defaultView?.getSelection?.();
  if (!sel || typeof doc.createRange !== "function") return;
  const range = doc.createRange();
  const block = findLastEditableBlock(editor) || editor;
  const hasRealText = String(block.textContent || "").length > 0;
  const firstChild = /** @type {DomNodeLike | null} */ (block.firstChild);
  if (!hasRealText && firstChild && firstChild.nodeType === 1 && firstChild.tagName?.toLowerCase() === "br") {
    range.setStart(block, 0);
    range.collapse(true);
  } else {
    range.selectNodeContents(block);
    range.collapse(false);
  }
  sel.removeAllRanges();
  sel.addRange(range);
}

const TICKET_ID_PATTERN =
  "(?:GB-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}|[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})";
const TICKET_VALUE_RE = new RegExp(`^${TICKET_ID_PATTERN}$`, "i");
export const TICKET_MARKER = new RegExp(`(?:会话编号[：:]\\s*(${TICKET_ID_PATTERN}))`, "gi");

/** @param {string} token */
export function formatTicketMarker(token) {
  return `会话编号：${token}`;
}

/** @param {unknown} text */
export function extractTicketTokens(text) {
  /** @type {string[]} */
  const out = [];
  const raw = String(text ?? "");
  TICKET_MARKER.lastIndex = 0;
  let m;
  while ((m = TICKET_MARKER.exec(raw)) !== null) {
    const val = m[1] || m[2];
    if (val) out.push(val);
  }
  TICKET_MARKER.lastIndex = 0;
  return out;
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 * @param {{ blank?: boolean }} [options]
 */
function appendParagraphBreak(editor, doc, { blank = false } = {}) {
  const beforeBlocks = editor.children?.length ?? 0;
  let broke = false;
  if (typeof doc.execCommand === "function") {
    try {
      broke = Boolean(doc.execCommand("insertParagraph", false));
    } catch {}
  }
  const afterBlocks = editor.children?.length ?? 0;
  if (!broke || afterBlocks <= beforeBlocks) {
    const p = doc.createElement("p");
    if (blank) p.append(doc.createElement("br"));
    editor.append(p);
    moveCaretToEnd(editor, doc);
    return true;
  }
  return false;
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 * @param {string} line
 */
function appendPlainLine(editor, doc, line) {
  if (!line) return false;
  let lineInserted = false;
  if (typeof doc.execCommand === "function") {
    try {
      const beforeLen = getEditorPlainText(editor).length;
      if (doc.execCommand("insertText", false, line)) {
        lineInserted = getEditorPlainText(editor).length > beforeLen;
      }
    } catch {}
  }
  if (!lineInserted) {
    const block = findLastEditableBlock(editor) || editor;
    const firstChild = /** @type {DomNodeLike | null} */ (block.firstChild);
    if (
      firstChild &&
      firstChild.nodeType === 1 &&
      firstChild.tagName?.toLowerCase() === "br" &&
      String(block.textContent || "").length === 0
    ) {
      firstChild.remove?.();
    }
    block.append(doc.createTextNode(line));
    moveCaretToEnd(editor, doc);
    return true;
  }
  return false;
}

/**
 * 向草稿编辑器安全填入会话编号凭证。
 * @param {ComposerEditor | null | undefined} editor
 * @param {string} token
 * @param {Document} [doc]
 * @param {{ headerMode?: boolean }} [options]
 */
export function fillChatTicketDraft(editor, token, doc = document, { headerMode = false } = {}) {
  const cleanToken = String(token ?? "").trim();
  if (!TICKET_VALUE_RE.test(cleanToken)) throw new Error(tr("overlay.errInvalidToken"));
  const marker = formatTicketMarker(cleanToken);
  const before = getEditorPlainText(editor);
  const existingTokens = extractTicketTokens(before);
  if (existingTokens.some((value) => value.toLowerCase() !== cleanToken.toLowerCase())) {
    throw new Error(tr("overlay.errOtherToken"));
  }
  if (existingTokens.length) return;
  moveCaretToEnd(editor, doc);
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const addition = headerMode
      ? (before.trim() ? "\n" : "") + marker + "\n\n"
      : (before.trim() ? "\n" : "") + marker;
    editor.setRangeText(addition, before.length, before.length, "end");
    editor.dispatchEvent(makeInputEvent("input", "insertText", addition));
    return;
  }
  if (headerMode) {
    let anyDomFallback = false;
    if (before.trim().length > 0) {
      anyDomFallback = appendParagraphBreak(editor, doc) || anyDomFallback;
    }
    anyDomFallback = appendPlainLine(editor, doc, marker) || anyDomFallback;
    anyDomFallback = appendParagraphBreak(editor, doc, { blank: true }) || anyDomFallback;
    anyDomFallback = appendParagraphBreak(editor, doc) || anyDomFallback;
    if (anyDomFallback) {
      const inp = makeInputEvent("input", "insertText", `\n${marker}\n\n`);
      if (inp) editor.dispatchEvent(inp);
    }
    moveCaretToEnd(editor, doc);
    return;
  }
  let anyDomFallback = false;
  if (before.trim().length > 0) {
    anyDomFallback = appendParagraphBreak(editor, doc) || anyDomFallback;
  }
  const beforeInsertLen = getEditorPlainText(editor).length;
  anyDomFallback = appendPlainLine(editor, doc, marker) || anyDomFallback;
  if (getEditorPlainText(editor).length <= beforeInsertLen) {
    throw new Error(tr("overlay.errCannotInsert"));
  }
  if (anyDomFallback) {
    const inp = makeInputEvent("input", "insertText", marker);
    if (inp) editor.dispatchEvent(inp);
  }
  moveCaretToEnd(editor, doc);
}

/**
 * @param {DomNodeLike | null | undefined} node
 * @returns {string}
 */
function extractBlockTextWithBreaks(node) {
  if (!node) return "";
  if (node.nodeType === 3) {
    return String(node.nodeValue ?? "").replace(/\u200b/g, "");
  }
  const tag = node.tagName?.toLowerCase();
  if (tag === "br") return "\n";
  const children = node.childNodes;
  if (!children || children.length === 0) {
    return String(node.textContent ?? "").replace(/\u200b/g, "");
  }
  let out = "";
  for (let i = 0; i < children.length; i++) {
    const ch = /** @type {DomNodeLike} */ (children[i]);
    if (ch.nodeType === 1 && ch.tagName?.toLowerCase() === "br" && i === children.length - 1) {
      continue;
    }
    out += extractBlockTextWithBreaks(ch);
  }
  return out;
}

/** @param {ComposerEditor | null | undefined} editor */
function extractEditorDraftText(editor) {
  if (!editor) return "";
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    return String(editor.value ?? "").replace(/\r\n?/g, "\n");
  }
  const children = editor.children;
  if (children && children.length > 0) {
    /** @type {string[]} */
    const blocks = [];
    let hasBlockEl = false;
    /** @param {DomNodeLike | null | undefined} parent */
    const collectBlocks = (parent) => {
      for (const rawChild of parent?.children || []) {
        const child = /** @type {DomNodeLike} */ (rawChild);
        const tag = child?.tagName?.toLowerCase();
        if (tag === "ul" || tag === "ol") {
          hasBlockEl = true;
          collectBlocks(child);
        } else if (
          tag === "p" ||
          tag === "div" ||
          tag === "li" ||
          tag === "pre" ||
          tag === "blockquote" ||
          /^h[1-6]$/.test(tag || "")
        ) {
          hasBlockEl = true;
          blocks.push(extractBlockTextWithBreaks(child));
        }
      }
    };
    collectBlocks(editor);
    if (hasBlockEl) {
      return blocks.join("\n").replace(/\r\n?/g, "\n");
    }
  }
  return String(editor.innerText ?? editor.textContent ?? "")
    .replace(/\u200b/g, "")
    .replace(/\r\n?/g, "\n");
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 */
function clearEditorContent(editor, doc) {
  if (!editor) return;
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    editor.value = "";
    try {
      editor.setSelectionRange?.(0, 0);
    } catch {}
    const inp = makeInputEvent("input", "deleteContentBackward", null);
    if (inp) editor.dispatchEvent(inp);
    return;
  }

  const sel = globalThis.getSelection?.() || doc.defaultView?.getSelection?.();
  if (sel && typeof doc.createRange === "function" && typeof doc.execCommand === "function") {
    try {
      const range = doc.createRange();
      range.selectNodeContents(editor);
      sel.removeAllRanges();
      sel.addRange(range);
      doc.execCommand("delete", false);
    } catch {}
  }

  if (getEditorPlainText(editor).replace(/[\u200b-\u200d\ufeff]/g, "").length > 0 && typeof doc.execCommand === "function") {
    try {
      doc.execCommand("selectAll", false);
      doc.execCommand("delete", false);
    } catch {}
  }

  if (getEditorPlainText(editor).replace(/[\u200b-\u200d\ufeff]/g, "").length > 0) {
    while (editor.firstChild) {
      editor.firstChild.remove?.();
    }
    const p = doc.createElement("p");
    p.append(doc.createElement("br"));
    editor.append(p);
    const inp = makeInputEvent("input", "deleteContentBackward", null);
    if (inp) editor.dispatchEvent(inp);
  }

  moveCaretToStart(editor, doc, 0);
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 * @param {string} draftText
 * @param {{ afterChip?: boolean }} [options]
 */
function restoreEditorDraftText(editor, doc, draftText, { afterChip = false } = {}) {
  if (!editor || !draftText) return;
  const normalizedDraft = String(draftText).replace(/\r\n?/g, "\n");
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const cur = String(editor.value ?? "");
    const needsSpace = afterChip && cur.length > 0 && !/\s$/.test(cur) && !/^\s/.test(normalizedDraft);
    const addition = (needsSpace ? " " : "") + normalizedDraft;
    editor.value = afterChip ? cur + addition : normalizedDraft;
    const end = editor.value.length;
    try {
      editor.setSelectionRange?.(end, end);
    } catch {}
    const inp = makeInputEvent("input", "insertText", addition);
    if (inp) editor.dispatchEvent(inp);
    return;
  }

  moveCaretToEnd(editor, doc);
  const lastBlockText = String((findLastEditableBlock(editor) || editor).textContent ?? "");
  const needsSpace = afterChip && lastBlockText.length > 0 && !/\s$/.test(lastBlockText) && !/^\s/.test(normalizedDraft);
  const textToInsert = (needsSpace ? " " : "") + normalizedDraft;
  const lines = textToInsert.split("\n");

  let anyDomFallback = false;
  for (let i = 0; i < lines.length; i++) {
    if (i > 0) {
      anyDomFallback = appendParagraphBreak(editor, doc, { blank: lines[i].length === 0 }) || anyDomFallback;
    }
    const line = lines[i];
    if (line.length > 0) {
      anyDomFallback = appendPlainLine(editor, doc, line) || anyDomFallback;
    }
  }
  if (anyDomFallback) {
    const inp = makeInputEvent("input", "insertText", textToInsert);
    if (inp) editor.dispatchEvent(inp);
  }

  moveCaretToEnd(editor, doc);
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 */
function fireAtMentionPoke(editor, doc) {
  const inp = makeInputEvent("input", "insertText", "@");
  if (inp) editor.dispatchEvent(inp);
  try {
    doc.dispatchEvent?.(new Event("selectionchange"));
  } catch {}
  const ku = makeKeyEvent("keyup", "@", "Digit2", true);
  if (ku) editor.dispatchEvent(ku);
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 */
function insertAtTrigger(editor, doc) {
  moveCaretToStart(editor, doc, 0);
  const before = getEditorPlainText(editor);
  const needsTrailSpace = before.trim().length > 0 && !/^\s/.test(before);
  const insertedText = needsTrailSpace ? "@ " : "@";

  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    editor.value = insertedText + before;
    editor.setSelectionRange?.(1, 1);
    const inp = makeInputEvent("input", "insertText", "@");
    if (inp) editor.dispatchEvent(inp);
    return { method: "textarea", insertedText };
  }

  /** @param {string} text */
  const execInsert = (text) => {
    if (typeof doc.execCommand !== "function") return false;
    try {
      return Boolean(doc.execCommand("insertText", false, text));
    } catch {
      return false;
    }
  };

  let method = "none";
  if (needsTrailSpace) {
    const preSpace = getEditorPlainText(editor);
    if (execInsert(" ") && getEditorPlainText(editor) !== preSpace) {
      moveCaretToStart(editor, doc, 0);
    }
  }

  const preAt = getEditorPlainText(editor);
  if (execInsert("@")) {
    method = "execCommand";
  }

  let current = getEditorPlainText(editor);
  if (current === preAt) {
    moveCaretToStart(editor, doc, 0);
    const bi = makeInputEvent("beforeinput", "insertText", "@");
    if (bi) editor.dispatchEvent(bi);
    current = getEditorPlainText(editor);
    if (current !== preAt) method = "beforeinput";
  }

  if (current === preAt) {
    const block = findFirstEditableBlock(editor) || editor;
    const domText = needsTrailSpace && !/^\s/.test(preAt) ? "@ " : "@";
    const node = doc.createTextNode(domText);
    if (block.firstChild) {
      block.insertBefore(node, block.firstChild);
    } else {
      block.append(node);
    }
    moveCaretToStart(editor, doc, 1);
    const inp = makeInputEvent("input", "insertText", "@");
    if (inp) editor.dispatchEvent(inp);
    method = "dom";
  }

  current = getEditorPlainText(editor);
  if (!before.startsWith("@") && current.startsWith("@@") && typeof doc.execCommand === "function") {
    try {
      moveCaretToStart(editor, doc, 2);
      doc.execCommand("delete", false);
    } catch {}
  }

  moveCaretToStart(editor, doc, 1);
  return { method, insertedText };
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 * @param {string} [insertedText]
 */
function revertAtTrigger(editor, doc, insertedText = "@") {
  if (!editor) return;
  const prefix = insertedText || "@";
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const cur = String(editor.value ?? "");
    if (cur.startsWith(prefix)) {
      editor.value = cur.slice(prefix.length);
      editor.dispatchEvent(new Event("input", { bubbles: true }));
    } else if (cur.startsWith("@")) {
      editor.value = cur.slice(1);
      editor.dispatchEvent(new Event("input", { bubbles: true }));
    }
    return;
  }

  const beforeRevert = getEditorPlainText(editor);
  const removeLen = beforeRevert.startsWith(prefix) ? prefix.length : beforeRevert.startsWith("@") ? 1 : 0;
  if (removeLen === 0) return;

  if (typeof doc.execCommand === "function") {
    try {
      moveCaretToStart(editor, doc, removeLen);
      for (let i = 0; i < removeLen; i++) {
        doc.execCommand("delete", false);
      }
      if (getEditorPlainText(editor).length <= beforeRevert.length - removeLen) {
        return;
      }
    } catch {}
  }

  const block = findFirstEditableBlock(editor) || editor;
  const firstNode = block?.firstChild;
  if (firstNode && firstNode.nodeType === 3) {
    const val = String(firstNode.nodeValue || "");
    let rest = null;
    if (val.startsWith(prefix)) rest = val.slice(prefix.length);
    else if (val.startsWith("@")) rest = val.slice(1);
    if (rest !== null) {
      if (rest.length > 0) firstNode.nodeValue = rest;
      else firstNode.remove();
      const inp = makeInputEvent("input", "deleteContentBackward", null);
      if (inp) editor.dispatchEvent(inp);
    }
  }
}

/** @param {DomNodeLike | null | undefined} elNode */
function dispatchSafeClick(elNode) {
  if (!elNode) return;
  const opts = { bubbles: true, cancelable: true, composed: true };
  try {
    if (typeof globalThis.PointerEvent === "function") {
      elNode.dispatchEvent(new globalThis.PointerEvent("pointerdown", opts));
    }
  } catch {}
  try {
    if (typeof globalThis.MouseEvent === "function") {
      elNode.dispatchEvent(new globalThis.MouseEvent("mousedown", opts));
      elNode.dispatchEvent(new globalThis.MouseEvent("mouseup", opts));
    }
  } catch {}
  elNode.click();
}

/** @param {Document} doc */
function dismissFloatingMenus(doc) {
  const esc = makeKeyEvent("keydown", "Escape", "Escape", false);
  if (esc) {
    const target = doc.activeElement || doc.body;
    target?.dispatchEvent?.(esc);
  }
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {string} name
 */
function findMentionChipNode(editor, name) {
  const norm = normalizeConnectorName(name).toLowerCase();
  if (!editor || !norm) return null;
  const candidates = editor.querySelectorAll?.(
    '[contenteditable="false"], [data-mention], [data-extension-name], [class*="mention"], [class*="chip"], span'
  );
  if (!candidates) return null;
  let best = null;
  for (const node of candidates) {
    const tag = node.tagName?.toLowerCase();
    const isNonEditable = node.getAttribute?.("contenteditable") === "false";
    if ((tag === "p" || tag === "div") && !isNonEditable) continue;
    const text = normalizeConnectorName(node.textContent || node.getAttribute?.("data-extension-name") || "").toLowerCase();
    if (text !== norm) continue;
    best = node;
    let cur = node;
    while (cur.parentElement && cur.parentElement !== editor) {
      const p = cur.parentElement;
      const pTag = p.tagName?.toLowerCase();
      if ((pTag === "p" || pTag === "div") && p.getAttribute?.("contenteditable") !== "false") break;
      const pText = normalizeConnectorName(p.textContent || "").toLowerCase();
      if (pText !== norm) break;
      cur = p;
    }
    return cur;
  }
  return best;
}

/**
 * @param {DomNodeLike | null | undefined} root
 * @returns {{ node: Text, index: number, length: number } | null}
 */
function findFirstTicketTextNode(root) {
  if (!root) return null;
  const children = root.childNodes || root.children || [];
  for (const rawCh of children) {
    const ch = /** @type {DomNodeLike} */ (rawCh);
    if (ch.nodeType === 3) {
      const val = String(ch.nodeValue ?? "");
      TICKET_MARKER.lastIndex = 0;
      const m = TICKET_MARKER.exec(val);
      TICKET_MARKER.lastIndex = 0;
      if (m) return { node: /** @type {Text} */ (/** @type {unknown} */ (ch)), index: m.index, length: m[0].length };
    } else if (ch.nodeType === 1 || ch.children) {
      const found = findFirstTicketTextNode(ch);
      if (found) return found;
    }
  }
  return null;
}

/** @param {unknown} text */
function stripTicketMarkersFromText(text) {
  return String(text ?? "").replace(new RegExp(`[ \\t]*${TICKET_MARKER.source}[ \\t]*`, "gi"), (m, ...args) => {
    const offset = args[args.length - 2];
    const full = String(args[args.length - 1] ?? "");
    const beforeCh = offset > 0 ? full[offset - 1] : "";
    const afterCh = offset + m.length < full.length ? full[offset + m.length] : "";
    return beforeCh && afterCh && !/\s/.test(beforeCh) && !/\s/.test(afterCh) ? " " : "";
  });
}

/**
 * @param {ComposerEditor | null | undefined} editor
 * @param {Document} doc
 */
function removeTicketMarkersFromEditor(editor, doc) {
  let removedAny = false;
  for (let guard = 0; guard < 6; guard++) {
    const hit = findFirstTicketTextNode(editor);
    if (!hit) break;
    removedAny = true;
    const { node, index, length } = hit;
    const val = String(node.nodeValue ?? "");
    let start = index;
    let end = index + length;
    if (end < val.length && /[ \t]/.test(val[end])) {
      end += 1;
    } else if (start > 0 && /[ \t]/.test(val[start - 1])) {
      start -= 1;
    }
    let deletedByExec = false;
    const sel = globalThis.getSelection?.() || doc.defaultView?.getSelection?.();
    if (sel && typeof doc.createRange === "function" && typeof doc.execCommand === "function") {
      try {
        const range = doc.createRange();
        range.setStart(node, start);
        range.setEnd(node, end);
        sel.removeAllRanges();
        sel.addRange(range);
        deletedByExec = Boolean(doc.execCommand("delete", false));
      } catch {
        deletedByExec = false;
      }
    }
    if (!deletedByExec || (node.isConnected !== false && extractTicketTokens(node.nodeValue).length > 0)) {
      const nextVal = val.slice(0, start) + val.slice(end);
      if (nextVal.length > 0) node.nodeValue = nextVal;
      else node.remove?.();
      const inp = makeInputEvent("input", "deleteContentBackward", null);
      if (inp) editor.dispatchEvent(inp);
    }
  }
  const stillRaw = getEditorPlainText(editor);
  TICKET_MARKER.lastIndex = 0;
  if (TICKET_MARKER.test(stillRaw)) {
    TICKET_MARKER.lastIndex = 0;
    const blocks = editor.children && editor.children.length > 0 ? [...editor.children] : [editor];
    for (const b of blocks) {
      const txt = String(b.textContent ?? "");
      TICKET_MARKER.lastIndex = 0;
      if (!TICKET_MARKER.test(txt)) continue;
      TICKET_MARKER.lastIndex = 0;
      b.textContent = stripTicketMarkersFromText(txt);
      removedAny = true;
    }
    const inp = makeInputEvent("input", "deleteContentBackward", null);
    if (inp) editor.dispatchEvent(inp);
  }
  TICKET_MARKER.lastIndex = 0;
  return removedAny;
}

/**
 * 从当前输入框中安全停用并剥离连接器芯片与会话编号标记。
 * @param {{ doc?: Document, pillEl?: Element | null, targetName?: string }} [options]
 */
export function deactivateGeminiConnector({ doc = document, pillEl = null, targetName = "" } = {}) {
  const editor = findComposerEditor(doc, pillEl);
  const wanted = normalizeConnectorName(targetName);
  if (!editor || !wanted) {
    return { status: "deactivated", removedFromEditor: false, name: wanted };
  }
  const hasMention = hasConnectorMentionInEditor(editor, wanted);
  TICKET_MARKER.lastIndex = 0;
  const hasTicket = TICKET_MARKER.test(getEditorPlainText(editor));
  TICKET_MARKER.lastIndex = 0;
  if (!hasMention && !hasTicket) {
    return { status: "deactivated", removedFromEditor: false, name: wanted };
  }

  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const escaped = wanted.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const nextVal = stripTicketMarkersFromText(
      String(editor.value ?? "").replace(new RegExp(`\\s*\\ufeff${escaped}\\ufeff\\s*`, "gi"), " ")
    ).replace(/^[ \t]+|[ \t]+$/g, "");
    editor.value = nextVal;
    const inp = makeInputEvent("input", "deleteContentBackward", null);
    if (inp) editor.dispatchEvent(inp);
    return { status: "deactivated", removedFromEditor: true, name: wanted };
  }

  editor.focus?.();
  let removed = false;
  for (let guard = 0; guard < 6; guard++) {
    const chip = findMentionChipNode(editor, wanted);
    if (!chip) break;
    removed = true;
    const sel = globalThis.getSelection?.() || doc.defaultView?.getSelection?.();
    let deletedByExec = false;
    if (sel && typeof doc.createRange === "function" && typeof doc.execCommand === "function") {
      try {
        const range = doc.createRange();
        range.selectNode(chip);
        const nextSib = chip.nextSibling;
        const prevSib = chip.previousSibling;
        if (nextSib && nextSib.nodeType === 3 && /^\s/.test(String(nextSib.nodeValue || ""))) {
          range.setEnd(nextSib, 1);
        }
        if (prevSib && prevSib.nodeType === 3 && /\s$/.test(String(prevSib.nodeValue || ""))) {
          const prevVal = String(prevSib.nodeValue || "");
          if (prevVal.length > 0 && (!nextSib || !String(nextSib.nodeValue || "").trim())) {
            range.setStart(prevSib, prevVal.length - 1);
          }
        }
        sel.removeAllRanges();
        sel.addRange(range);
        deletedByExec = Boolean(doc.execCommand("delete", false));
      } catch {
        deletedByExec = false;
      }
    }
    if (!deletedByExec || chip.isConnected) {
      const nextSib = chip.nextSibling;
      chip.remove();
      if (nextSib && nextSib.nodeType === 3) {
        const cleaned = String(nextSib.nodeValue || "").replace(/^[\u200b-\u200d\ufeff]*\s?/, "");
        if (cleaned) nextSib.nodeValue = cleaned;
        else nextSib.remove();
      }
      const inp = makeInputEvent("input", "deleteContentBackward", null);
      if (inp) editor.dispatchEvent(inp);
    }
  }

  const escaped = wanted.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const rawAfter = getEditorPlainText(editor);
  if (rawAfter.toLowerCase().includes(`\ufeff${wanted.toLowerCase()}\ufeff`)) {
    const mentionRe = new RegExp(`\\s*\\ufeff${escaped}\\ufeff\\s*`, "gi");
    const blocks = editor.children && editor.children.length > 0 ? [...editor.children] : [editor];
    for (const block of blocks) {
      let cleanedChild = false;
      for (const ch of [...(block.childNodes || [])]) {
        if (ch.nodeType === 3 && String(ch.nodeValue || "").toLowerCase().includes(`\ufeff${wanted.toLowerCase()}\ufeff`)) {
          const cleaned = String(ch.nodeValue).replace(mentionRe, " ").trim();
          if (cleaned) ch.nodeValue = cleaned;
          else ch.remove();
          cleanedChild = true;
          removed = true;
        }
      }
      if (!cleanedChild && String(block.textContent || "").toLowerCase().includes(`\ufeff${wanted.toLowerCase()}\ufeff`)) {
        block.textContent = String(block.textContent).replace(mentionRe, " ").trim();
        removed = true;
      }
    }
    const inp = makeInputEvent("input", "deleteContentBackward", null);
    if (inp) editor.dispatchEvent(inp);
  }

  if (removeTicketMarkersFromEditor(editor, doc)) {
    removed = true;
  }

  if (removed && editor.children && editor.children.length > 1) {
    let trimmedLeading = false;
    while (editor.children.length > 1) {
      const first = editor.children[0];
      const tag = first?.tagName?.toLowerCase();
      if (tag !== "p" && tag !== "div") break;
      const firstClean = String(first.textContent ?? "").replace(/[\u200b-\u200d\ufeff]/g, "").trim();
      if (firstClean.length > 0) break;
      first.remove?.();
      trimmedLeading = true;
    }
    if (trimmedLeading) {
      const inp = makeInputEvent("input", "deleteContentBackward", null);
      if (inp) editor.dispatchEvent(inp);
    }
  }

  const plainNow = getEditorPlainText(editor).replace(/[\u200b-\u200d\ufeff]/g, "");
  if (plainNow.length > 0 && plainNow.trim().length === 0 && typeof doc.execCommand === "function") {
    try {
      doc.execCommand("selectAll", false);
      doc.execCommand("delete", false);
    } catch {}
  }

  moveCaretToEnd(editor, doc);
  return { status: "deactivated", removedFromEditor: removed, name: wanted };
}

/**
 * 一键向输入框头部挂载 Gemini `@` 连接器芯片并保留用户原有草稿。
 * @param {{
 *   doc?: Document,
 *   pillEl?: Element | null,
 *   targetName?: string,
 *   timeoutMs?: number,
 *   pollMs?: number,
 *   beforeRestore?: ((ctx: { editor: ComposerEditor, stashedDraft: string, name: string, autoDetected: boolean }) => Promise<void> | void) | null
 * }} [options]
 */
export async function activateGeminiConnector({
  doc = document,
  pillEl = null,
  targetName = "",
  timeoutMs = 1500,
  pollMs = 16,
  beforeRestore = null,
} = {}) {
  const editor = findComposerEditor(doc, pillEl);
  if (!editor) {
    return { status: "no_editor" };
  }
  const wanted = normalizeConnectorName(targetName);
  if (wanted && hasConnectorMentionInEditor(editor, wanted)) {
    moveCaretToEnd(editor, doc);
    return { status: "already_active", name: wanted };
  }

  const initialText = getEditorPlainText(editor);
  const hasLeadingAt = /^@(?:\s|$)/.test(initialText);
  let menu = hasLeadingAt
    ? extractConnectorMenuCandidates(doc)
    : { all: [], apps: [], customApps: [], skills: [] };
  let inserted = { method: "reused", insertedText: "" };
  let stashedDraft = "";
  const rootEl = doc.documentElement;
  let suppressedOverlay = false;

  const rollbackStashedOrAt = () => {
    if (stashedDraft) {
      clearEditorContent(editor, doc);
      restoreEditorDraftText(editor, doc, stashedDraft, { afterChip: false });
      stashedDraft = "";
      return;
    }
    if (inserted.insertedText) revertAtTrigger(editor, doc, inserted.insertedText);
  };

  try {
    if (menu.all.length === 0) {
      const openMenus = [...doc.querySelectorAll('[role="menu"]')].filter(isElementVisibleForMention);
      if (openMenus.length > 0) {
        dismissFloatingMenus(doc);
        await new Promise((r) => setTimeout(r, 36));
      }

      const preExistingNodes = new Set(
        [...doc.querySelectorAll('[role="menuitem"], [role="option"]')].filter(isElementVisibleForMention)
      );

      if (rootEl?.setAttribute) {
        rootEl.setAttribute("data-gb-activating-mention", "1");
        suppressedOverlay = true;
      }

      editor.click?.();
      editor.focus?.();
      await new Promise((r) => setTimeout(r, 50));

      const rawDraft = extractEditorDraftText(editor);
      const trimmedDraft = rawDraft.trim();
      if (trimmedDraft.length > 0 && !/^@+$/.test(trimmedDraft)) {
        stashedDraft = rawDraft;
        clearEditorContent(editor, doc);
        await new Promise((r) => setTimeout(r, 25));
      } else if (/^@+$/.test(trimmedDraft)) {
        clearEditorContent(editor, doc);
        await new Promise((r) => setTimeout(r, 25));
      }

      inserted = insertAtTrigger(editor, doc);

      const startedAt = Date.now();
      const deadline = startedAt + timeoutMs;
      let poked = false;
      while (Date.now() <= deadline) {
        menu = extractConnectorMenuCandidates(doc, { excludeNodes: preExistingNodes });
        if (menu.all.length > 0) break;
        if (!poked && Date.now() - startedAt >= 240) {
          poked = true;
          if (getEditorPlainText(editor).startsWith("@")) {
            moveCaretToStart(editor, doc, 1);
            fireAtMentionPoke(editor, doc);
          }
        }
        await new Promise((r) => setTimeout(r, pollMs));
      }
    }

    if (menu.all.length === 0) {
      rollbackStashedOrAt();
      dismissFloatingMenus(doc);
      return { status: "menu_timeout" };
    }

    const wantedLower = wanted.toLowerCase();
    /** @type {OverlayMentionCandidate | null} */
    let matched = null;
    let autoDetected = false;

    if (wantedLower) {
      matched =
        menu.apps.find((it) => it.name.toLowerCase() === wantedLower) ||
        menu.all.find((it) => it.name.toLowerCase() === wantedLower) ||
        menu.customApps.find((it) => it.name.toLowerCase().includes(wantedLower)) ||
        null;
    }

    if (!matched) {
      if (menu.customApps.length === 1) {
        matched = menu.customApps[0];
        autoDetected = true;
      } else if (menu.customApps.length > 1) {
        rollbackStashedOrAt();
        dismissFloatingMenus(doc);
        return {
          status: "needs_choice",
          candidates: menu.customApps.map((it) => it.name),
        };
      } else {
        rollbackStashedOrAt();
        dismissFloatingMenus(doc);
        return {
          status: "not_found",
          wanted,
          availableApps: menu.apps.map((it) => it.name),
        };
      }
    }

    dispatchSafeClick(matched.el);
    const closeDeadline = Date.now() + 180;
    while (Date.now() < closeDeadline) {
      if (!matched.el.isConnected || extractConnectorMenuCandidates(doc).all.length === 0) break;
      await new Promise((r) => setTimeout(r, 16));
    }
    await new Promise((r) => setTimeout(r, 25));
    if (suppressedOverlay && rootEl?.removeAttribute) {
      rootEl.removeAttribute("data-gb-activating-mention");
      suppressedOverlay = false;
    }
    let beforeRestoreError = null;
    if (typeof beforeRestore === "function") {
      try {
        await beforeRestore({ editor, stashedDraft, name: matched.name, autoDetected });
      } catch (err) {
        beforeRestoreError = err;
      }
    }
    if (stashedDraft) {
      let textToRestore = stashedDraft;
      const editorNow = getEditorPlainText(editor);
      if (extractTicketTokens(editorNow).length > 0) {
        textToRestore = stripTicketMarkersFromText(textToRestore).replace(/^(?:[ \t]*\n)+/, "").replace(/^[ \t]+/, "");
      }
      if (textToRestore.trim().length > 0) {
        restoreEditorDraftText(editor, doc, textToRestore, { afterChip: true });
      } else {
        moveCaretToEnd(editor, doc);
      }
      stashedDraft = "";
    } else {
      moveCaretToEnd(editor, doc);
    }
    if (beforeRestoreError) throw beforeRestoreError;

    return {
      status: "activated",
      name: matched.name,
      autoDetected,
    };
  } finally {
    if (suppressedOverlay && rootEl?.removeAttribute) {
      rootEl.removeAttribute("data-gb-activating-mention");
    }
  }
}

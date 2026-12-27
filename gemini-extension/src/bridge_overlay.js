// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 智枢页内嵌入式控制台（模块化单文件构建产物 · closed Shadow DOM 隔离）

// src/overlay/entry.js
import { loadCachedLangPref, onLangChange, t as tr10 } from "./i18n.js";
import { el as el7, formatRemaining as formatRemaining2 } from "./renderers.js";

// src/overlay/approval_card.js
import { t as tr3 } from "./i18n.js";
import { el, formatAction as formatAction2, formatRemaining, isHighRiskItem } from "./renderers.js";

// src/overlay/connector_editor.js
import { t as tr } from "./i18n.js";
var BUILTIN_GEMINI_APPS = /* @__PURE__ */ new Set([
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
  "github"
]);
function normalizeConnectorName(value) {
  return String(value ?? "").replace(/[\u200b-\u200d\ufeff]/g, "").replace(/^@+/, "").replace(/\s+/g, " ").trim();
}
function isSkillFooterText(text) {
  const s = String(text ?? "").trim().toLowerCase();
  return /^查看所有\s*skill/.test(s) || /^view all\s*skills?/.test(s) || /^see all\s*skills?/.test(s);
}
function isAppFooterText(text) {
  const s = String(text ?? "").trim().toLowerCase();
  return /^查看所有关联应用/.test(s) || /^查看所有应用/.test(s) || /^view all\s*(connected\s*)?(apps|extensions)/.test(s) || /^manage\s*(connected\s*)?(apps|extensions)/.test(s);
}
var NON_CONNECTOR_MENU_RE = /^(?:上传文件|上传图片|上传照片|从云端硬盘添加|从\s*google\s*云端硬盘添加|添加文件|导入代码|拍照|截图|upload\s+files?|upload\s+(?:image|photo)s?|add\s+from\s+(?:google\s+)?drive|import\s+code|take\s+photo|attach\s+files?)(?:[\s.,，。:：]|$)/i;
function isNonConnectorMenuText(text) {
  return NON_CONNECTOR_MENU_RE.test(String(text ?? "").trim());
}
function parseMentionMenuItem(elNode) {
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
    const firstLine = (rawInner || aria).split(/\r?\n/).map((l) => l.trim()).find(Boolean) || "";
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
    isFooterNav: isSkillFooter || isAppFooter
  };
}
function isElementVisibleForMention(elNode) {
  if (!elNode || !elNode.isConnected) return false;
  if (elNode.closest?.("[data-axon-host]")) return false;
  if (elNode.getAttribute?.("aria-hidden") === "true" || elNode.hidden) return false;
  const rect = elNode.getBoundingClientRect?.();
  if (rect && (rect.width === 0 || rect.height === 0)) {
    const style = typeof getComputedStyle === "function" ? getComputedStyle(
      /** @type {Element} */
      elNode
    ) : null;
    if (style && (style.display === "none" || style.visibility === "hidden")) return false;
    if (typeof window !== "undefined" && window.innerWidth > 0 && rect.width === 0 && rect.height === 0 && !elNode.hasAttribute?.("data-gb-test-visible")) {
      return false;
    }
  }
  return true;
}
function querySelectorAllDeep(root, selector) {
  const out = [];
  const visit = (node) => {
    if (!node || typeof node.querySelectorAll !== "function") return;
    for (const found of node.querySelectorAll(selector)) {
      out.push(found);
    }
    for (const child of node.querySelectorAll("*")) {
      if (child.shadowRoot && !child.hasAttribute?.("data-axon-host")) {
        visit(child.shadowRoot);
      }
    }
  };
  visit(root);
  return out;
}
function extractConnectorMenuCandidates(doc, { excludeNodes = null } = {}) {
  const filterNode = (node) => (!excludeNodes || !excludeNodes.has(node)) && isElementVisibleForMention(node);
  let rawNodes = [...doc.querySelectorAll('[role="menuitem"], [role="option"]')].filter(filterNode);
  if (rawNodes.length === 0) {
    rawNodes = querySelectorAllDeep(doc, '[role="menuitem"], [role="option"]').filter(filterNode);
  }
  const parsed = rawNodes.map(parseMentionMenuItem).filter((p) => p && !isNonConnectorMenuText(p.name) && !isNonConnectorMenuText(p.rawText));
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
function findComposerEditor(doc, pillEl = null) {
  const selectors = [
    '[contenteditable="true"][role="textbox"]',
    'rich-textarea [contenteditable="true"]',
    '[contenteditable="true"]',
    "textarea"
  ];
  const scopes = pillEl && pillEl.isConnected ? [pillEl, doc] : [doc];
  for (const scope of scopes) {
    for (const sel of selectors) {
      for (const candidate of scope.querySelectorAll(sel)) {
        if (candidate.closest?.("[data-axon-host]")) continue;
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
function hasConnectorMentionInEditor(editor, name) {
  const norm = normalizeConnectorName(name).toLowerCase();
  if (!editor || !norm) return false;
  const raw = editor.tagName === "TEXTAREA" || editor.tagName === "INPUT" ? String(editor.value ?? "") : String(editor.textContent ?? "");
  const lower = raw.toLowerCase();
  if (lower.includes(`\uFEFF${norm}\uFEFF`)) return true;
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
function getEditorPlainText(editor) {
  if (!editor) return "";
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") return String(editor.value ?? "");
  return String(editor.textContent ?? "");
}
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
      composed: true
    });
  } catch {
    return new Event(type, { bubbles: true, cancelable: true });
  }
}
function makeInputEvent(type, inputType, data) {
  const Ctor = typeof globalThis.InputEvent === "function" ? globalThis.InputEvent : globalThis.Event;
  if (!Ctor) return null;
  try {
    return new Ctor(type, {
      inputType,
      data,
      bubbles: true,
      cancelable: type === "beforeinput",
      composed: true
    });
  } catch {
    return new Event(type, { bubbles: true });
  }
}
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
function moveCaretToStart(editor, doc, offset = 0) {
  if (!editor) return;
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const len = String(editor.value ?? "").length;
    const pos = Math.max(0, Math.min(offset, len));
    try {
      editor.setSelectionRange?.(pos, pos);
    } catch {
    }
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
function moveCaretToEnd(editor, doc) {
  if (!editor) return;
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const len = String(editor.value ?? "").length;
    try {
      editor.setSelectionRange?.(len, len);
    } catch {
    }
    return;
  }
  const sel = globalThis.getSelection?.() || doc.defaultView?.getSelection?.();
  if (!sel || typeof doc.createRange !== "function") return;
  const range = doc.createRange();
  const block = findLastEditableBlock(editor) || editor;
  const hasRealText = String(block.textContent || "").length > 0;
  const firstChild = (
    /** @type {DomNodeLike | null} */
    block.firstChild
  );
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
var TICKET_ID_PATTERN = "(?:GB-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}|[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})";
var TICKET_VALUE_RE = new RegExp(`^${TICKET_ID_PATTERN}$`, "i");
var TICKET_MARKER = new RegExp(`(?:会话编号[：:]\\s*(${TICKET_ID_PATTERN}))`, "gi");
function formatTicketMarker(token) {
  return `会话编号：${token}`;
}
function extractTicketTokens(text) {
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
function appendParagraphBreak(editor, doc, { blank = false } = {}) {
  const beforeBlocks = editor.children?.length ?? 0;
  let broke = false;
  if (typeof doc.execCommand === "function") {
    try {
      broke = Boolean(doc.execCommand("insertParagraph", false));
    } catch {
    }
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
function appendPlainLine(editor, doc, line) {
  if (!line) return false;
  let lineInserted = false;
  if (typeof doc.execCommand === "function") {
    try {
      const beforeLen = getEditorPlainText(editor).length;
      if (doc.execCommand("insertText", false, line)) {
        lineInserted = getEditorPlainText(editor).length > beforeLen;
      }
    } catch {
    }
  }
  if (!lineInserted) {
    const block = findLastEditableBlock(editor) || editor;
    const firstChild = (
      /** @type {DomNodeLike | null} */
      block.firstChild
    );
    if (firstChild && firstChild.nodeType === 1 && firstChild.tagName?.toLowerCase() === "br" && String(block.textContent || "").length === 0) {
      firstChild.remove?.();
    }
    block.append(doc.createTextNode(line));
    moveCaretToEnd(editor, doc);
    return true;
  }
  return false;
}
function fillChatTicketDraft(editor, token, doc = document, { headerMode = false } = {}) {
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
    const addition = headerMode ? (before.trim() ? "\n" : "") + marker + "\n\n" : (before.trim() ? "\n" : "") + marker;
    editor.setRangeText(addition, before.length, before.length, "end");
    editor.dispatchEvent(makeInputEvent("input", "insertText", addition));
    return;
  }
  if (headerMode) {
    let anyDomFallback2 = false;
    if (before.trim().length > 0) {
      anyDomFallback2 = appendParagraphBreak(editor, doc) || anyDomFallback2;
    }
    anyDomFallback2 = appendPlainLine(editor, doc, marker) || anyDomFallback2;
    anyDomFallback2 = appendParagraphBreak(editor, doc, { blank: true }) || anyDomFallback2;
    anyDomFallback2 = appendParagraphBreak(editor, doc) || anyDomFallback2;
    if (anyDomFallback2) {
      const inp = makeInputEvent("input", "insertText", `
${marker}

`);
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
    const ch = (
      /** @type {DomNodeLike} */
      children[i]
    );
    if (ch.nodeType === 1 && ch.tagName?.toLowerCase() === "br" && i === children.length - 1) {
      continue;
    }
    out += extractBlockTextWithBreaks(ch);
  }
  return out;
}
function extractEditorDraftText(editor) {
  if (!editor) return "";
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    return String(editor.value ?? "").replace(/\r\n?/g, "\n");
  }
  const children = editor.children;
  if (children && children.length > 0) {
    const blocks = [];
    let hasBlockEl = false;
    const collectBlocks = (parent) => {
      for (const rawChild of parent?.children || []) {
        const child = (
          /** @type {DomNodeLike} */
          rawChild
        );
        const tag = child?.tagName?.toLowerCase();
        if (tag === "ul" || tag === "ol") {
          hasBlockEl = true;
          collectBlocks(child);
        } else if (tag === "p" || tag === "div" || tag === "li" || tag === "pre" || tag === "blockquote" || /^h[1-6]$/.test(tag || "")) {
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
  return String(editor.innerText ?? editor.textContent ?? "").replace(/\u200b/g, "").replace(/\r\n?/g, "\n");
}
function clearEditorContent(editor, doc) {
  if (!editor) return;
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    editor.value = "";
    try {
      editor.setSelectionRange?.(0, 0);
    } catch {
    }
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
    } catch {
    }
  }
  if (getEditorPlainText(editor).replace(/[\u200b-\u200d\ufeff]/g, "").length > 0 && typeof doc.execCommand === "function") {
    try {
      doc.execCommand("selectAll", false);
      doc.execCommand("delete", false);
    } catch {
    }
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
function restoreEditorDraftText(editor, doc, draftText, { afterChip = false } = {}) {
  if (!editor || !draftText) return;
  const normalizedDraft = String(draftText).replace(/\r\n?/g, "\n");
  editor.focus?.();
  if (editor.tagName === "TEXTAREA" || editor.tagName === "INPUT") {
    const cur = String(editor.value ?? "");
    const needsSpace2 = afterChip && cur.length > 0 && !/\s$/.test(cur) && !/^\s/.test(normalizedDraft);
    const addition = (needsSpace2 ? " " : "") + normalizedDraft;
    editor.value = afterChip ? cur + addition : normalizedDraft;
    const end = editor.value.length;
    try {
      editor.setSelectionRange?.(end, end);
    } catch {
    }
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
function fireAtMentionPoke(editor, doc) {
  const inp = makeInputEvent("input", "insertText", "@");
  if (inp) editor.dispatchEvent(inp);
  try {
    doc.dispatchEvent?.(new Event("selectionchange"));
  } catch {
  }
  const ku = makeKeyEvent("keyup", "@", "Digit2", true);
  if (ku) editor.dispatchEvent(ku);
}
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
    } catch {
    }
  }
  moveCaretToStart(editor, doc, 1);
  return { method, insertedText };
}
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
    } catch {
    }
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
function dispatchSafeClick(elNode) {
  if (!elNode) return;
  const opts = { bubbles: true, cancelable: true, composed: true };
  try {
    if (typeof globalThis.PointerEvent === "function") {
      elNode.dispatchEvent(new globalThis.PointerEvent("pointerdown", opts));
    }
  } catch {
  }
  try {
    if (typeof globalThis.MouseEvent === "function") {
      elNode.dispatchEvent(new globalThis.MouseEvent("mousedown", opts));
      elNode.dispatchEvent(new globalThis.MouseEvent("mouseup", opts));
    }
  } catch {
  }
  elNode.click();
}
function dismissFloatingMenus(doc) {
  const esc = makeKeyEvent("keydown", "Escape", "Escape", false);
  if (esc) {
    const target = doc.activeElement || doc.body;
    target?.dispatchEvent?.(esc);
  }
}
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
function findFirstTicketTextNode(root) {
  if (!root) return null;
  const children = root.childNodes || root.children || [];
  for (const rawCh of children) {
    const ch = (
      /** @type {DomNodeLike} */
      rawCh
    );
    if (ch.nodeType === 3) {
      const val = String(ch.nodeValue ?? "");
      TICKET_MARKER.lastIndex = 0;
      const m = TICKET_MARKER.exec(val);
      TICKET_MARKER.lastIndex = 0;
      if (m) return { node: (
        /** @type {Text} */
        /** @type {unknown} */
        ch
      ), index: m.index, length: m[0].length };
    } else if (ch.nodeType === 1 || ch.children) {
      const found = findFirstTicketTextNode(ch);
      if (found) return found;
    }
  }
  return null;
}
function stripTicketMarkersFromText(text) {
  return String(text ?? "").replace(new RegExp(`[ \\t]*${TICKET_MARKER.source}[ \\t]*`, "gi"), (m, ...args) => {
    const offset = args[args.length - 2];
    const full = String(args[args.length - 1] ?? "");
    const beforeCh = offset > 0 ? full[offset - 1] : "";
    const afterCh = offset + m.length < full.length ? full[offset + m.length] : "";
    return beforeCh && afterCh && !/\s/.test(beforeCh) && !/\s/.test(afterCh) ? " " : "";
  });
}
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
    if (!deletedByExec || node.isConnected !== false && extractTicketTokens(node.nodeValue).length > 0) {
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
function deactivateGeminiConnector({ doc = document, pillEl = null, targetName = "" } = {}) {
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
    const escaped2 = wanted.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const nextVal = stripTicketMarkersFromText(
      String(editor.value ?? "").replace(new RegExp(`\\s*\\ufeff${escaped2}\\ufeff\\s*`, "gi"), " ")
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
  if (rawAfter.toLowerCase().includes(`\uFEFF${wanted.toLowerCase()}\uFEFF`)) {
    const mentionRe = new RegExp(`\\s*\\ufeff${escaped}\\ufeff\\s*`, "gi");
    const blocks = editor.children && editor.children.length > 0 ? [...editor.children] : [editor];
    for (const block of blocks) {
      let cleanedChild = false;
      for (const ch of [...block.childNodes || []]) {
        if (ch.nodeType === 3 && String(ch.nodeValue || "").toLowerCase().includes(`\uFEFF${wanted.toLowerCase()}\uFEFF`)) {
          const cleaned = String(ch.nodeValue).replace(mentionRe, " ").trim();
          if (cleaned) ch.nodeValue = cleaned;
          else ch.remove();
          cleanedChild = true;
          removed = true;
        }
      }
      if (!cleanedChild && String(block.textContent || "").toLowerCase().includes(`\uFEFF${wanted.toLowerCase()}\uFEFF`)) {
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
    } catch {
    }
  }
  moveCaretToEnd(editor, doc);
  return { status: "deactivated", removedFromEditor: removed, name: wanted };
}
async function activateGeminiConnector({
  doc = document,
  pillEl = null,
  targetName = "",
  timeoutMs = 1500,
  pollMs = 16,
  beforeRestore = null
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
  let menu = hasLeadingAt ? extractConnectorMenuCandidates(doc) : { all: [], apps: [], customApps: [], skills: [] };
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
    let matched = null;
    let autoDetected = false;
    if (wantedLower) {
      matched = menu.apps.find((it) => it.name.toLowerCase() === wantedLower) || menu.all.find((it) => it.name.toLowerCase() === wantedLower) || menu.customApps.find((it) => it.name.toLowerCase().includes(wantedLower)) || null;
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
          candidates: menu.customApps.map((it) => it.name)
        };
      } else {
        rollbackStashedOrAt();
        dismissFloatingMenus(doc);
        return {
          status: "not_found",
          wanted,
          availableApps: menu.apps.map((it) => it.name)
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
      autoDetected
    };
  } finally {
    if (suppressedOverlay && rootEl?.removeAttribute) {
      rootEl.removeAttribute("data-gb-activating-mention");
    }
  }
}

// src/overlay/icons_and_utils.js
import { t as tr2 } from "./i18n.js";
import { formatAction } from "./renderers.js";
var ICON_PATHS = {
  shield: [
    ["path", { d: "M12 3l7 3v5c0 4.5-3 8.4-7 10-4-1.6-7-5.5-7-10V6l7-3Z" }],
    ["path", { d: "M9.2 12.2l1.9 1.9 3.8-4.1" }]
  ],
  bolt: [["path", { d: "M13 2L4.5 13.5h6L9.5 22 19.5 10.5h-6L13 2Z" }]],
  cloud: [
    ["path", { d: "M7.5 18.5h9.5a4 4 0 0 0 .8-7.9A5.5 5.5 0 0 0 7.2 9.2 3.8 3.8 0 0 0 7.5 18.5Z" }]
  ],
  alert: [
    ["path", { d: "M12 3.5L21 19.5H3L12 3.5Z" }],
    ["path", { d: "M12 10v4.2" }],
    ["circle", { cx: "12", cy: "16.8", r: "0.75", fill: "currentColor", stroke: "none" }]
  ],
  clock: [
    ["circle", { cx: "12", cy: "12", r: "8.5" }],
    ["path", { d: "M12 7.5V12l3 2" }]
  ],
  sliders: [
    ["path", { d: "M4 7h10M18 7h2M4 17h4M12 17h8" }],
    ["circle", { cx: "16", cy: "7", r: "2" }],
    ["circle", { cx: "10", cy: "17", r: "2" }]
  ],
  close: [["path", { d: "M6.5 6.5l11 11M17.5 6.5l-11 11" }]],
  minus: [["path", { d: "M6 12h12" }]],
  chevLeft: [["path", { d: "M14.5 6.5L9 12l5.5 5.5" }]],
  chevRight: [["path", { d: "M9.5 6.5L15 12l-5.5 5.5" }]],
  edit: [
    ["path", { d: "M12 20h8" }],
    ["path", { d: "M16.5 4.5a2.1 2.1 0 0 1 3 3L8.5 18.5l-4 1 1-4 11-11Z" }]
  ],
  trash: [
    ["path", { d: "M4.5 7h15M9.5 7V5a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v2" }],
    ["path", { d: "M7 7l.8 11.5a1.5 1.5 0 0 0 1.5 1.5h5.4a1.5 1.5 0 0 0 1.5-1.5L17 7" }]
  ],
  terminal: [
    ["rect", { x: "3.5", y: "5", width: "17", height: "14", rx: "2.5" }],
    ["path", { d: "M7.5 10l2.8 2.5-2.8 2.5M12.5 15h4" }]
  ],
  power: [
    ["path", { d: "M12 3.5v7.5" }],
    ["path", { d: "M7.2 6.8a7 7 0 1 0 9.6 0" }]
  ],
  spark: [
    [
      "path",
      {
        d: "M12 2.5C12.7 7.8 16.2 11.3 21.5 12C16.2 12.7 12.7 16.2 12 21.5C11.3 16.2 7.8 12.7 2.5 12C7.8 11.3 11.3 7.8 12 2.5Z",
        fill: "currentColor",
        stroke: "none"
      }
    ]
  ],
  plus: [["path", { d: "M12 5v14M5 12h14" }]],
  check: [["path", { d: "M5 12.5l4.5 4.5L19 7.5" }]],
  plug: [
    ["path", { d: "M12 22v-5" }],
    ["path", { d: "M9 8V2" }],
    ["path", { d: "M15 8V2" }],
    ["path", { d: "M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z" }]
  ],
  folder: [
    ["path", { d: "M3.5 7.5a2 2 0 0 1 2-2h4.2l1.8 2H18.5a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2v-9Z" }]
  ],
  message: [
    ["path", { d: "M21 12a8 8 0 0 1-11.6 7.1L4 20.5l1.4-4.9A8 8 0 1 1 21 12Z" }]
  ],
  key: [
    ["circle", { cx: "7.5", cy: "15.5", r: "4.5" }],
    ["path", { d: "M10.8 12.2L20 3M16.5 6.5l2.5 2.5M14 9l2 2" }]
  ]
};
function svgIcon(name, size = 14, extraClass = "") {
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
function actionIconName(action) {
  if (!action) return "terminal";
  if (action === "delete" || action === "delete_file") return "trash";
  if (action === "power" || action === "shutdown_pc" || action === "suspend_pc") return "power";
  if (action === "write" || action === "write_file" || action === "write_project_files" || action === "apply_patch" || action === "patch_project_files") {
    return "edit";
  }
  return "terminal";
}
function compareReleaseVersions(a, b) {
  const parse = (raw) => {
    const cleaned = String(raw ?? "").trim().replace(/^v/i, "");
    const m = cleaned.match(/^(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:-([0-9A-Za-z.-]+))?/);
    if (!m) return null;
    return {
      major: Number(m[1] || 0),
      minor: Number(m[2] || 0),
      patch: Number(m[3] || 0),
      pre: m[4] || ""
    };
  };
  const pa = parse(a);
  const pb = parse(b);
  if (!pa || !pb) return 0;
  for (
    const key of
    /** @type {const} */
    ["major", "minor", "patch"]
  ) {
    if (pa[key] !== pb[key]) return pa[key] > pb[key] ? 1 : -1;
  }
  if (!pa.pre && !pb.pre) return 0;
  if (!pa.pre) return 1;
  if (!pb.pre) return -1;
  return pa.pre === pb.pre ? 0 : pa.pre > pb.pre ? 1 : -1;
}
function summarizeDiff(diffText) {
  const lines = diffText.split("\n");
  let add = 0;
  let del = 0;
  for (const l of lines) {
    if (l.startsWith("+") && !l.startsWith("+++")) add += 1;
    else if (l.startsWith("-") && !l.startsWith("---")) del += 1;
  }
  return { total: lines.length, add, del };
}
function isEditableElement(node) {
  if (!node || !(node instanceof HTMLElement)) return false;
  const tag = node.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (node.isContentEditable) return true;
  return false;
}
function isVisibleRect(rect, minW = 24, minH = 16) {
  return Boolean(
    rect && rect.width >= minW && rect.height >= minH && rect.bottom > 0 && rect.top < window.innerHeight && rect.right > 0 && rect.left < window.innerWidth
  );
}
function buttonCleanText(node) {
  if (!node) return "";
  const elNode = (
    /** @type {DomNodeLike} */
    node
  );
  const raw = (elNode.innerText || elNode.textContent || "").replace(/\s+/g, " ").trim();
  if (raw) return raw;
  return (elNode.getAttribute?.("aria-label") || "").trim();
}
function isHomeUrlPath(pathname = location.pathname || "/") {
  return /^\/(?:u\/\d+\/)?(?:app\/?)?$/.test(pathname);
}
function prefersReducedMotion() {
  try {
    return Boolean(globalThis.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
  } catch {
    return false;
  }
}
function formatLiveCallLabel(action, summary = "") {
  const base = action ? formatAction(action) : tr2("overlay.mcpCalling");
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

// src/overlay/approval_card.js
function createApprovalCardController(ctx) {
  const { state, transport } = ctx;
  function activeApprovals() {
    return state.approvals.filter((a) => a.status === "pending" || a.status === "running");
  }
  async function submitDecision(item, decision) {
    if (!item || state.decidingIds.has(item.id)) return;
    state.allowMenuItemId = null;
    state.decidingIds.add(item.id);
    ctx.renderTop();
    try {
      const updated = await transport.decideApproval(item.id, decision);
      const idx = state.approvals.findIndex((x) => x.id === item.id);
      if (idx >= 0 && updated) state.approvals[idx] = updated;
      await ctx.refreshAll(decision === "allow_all" || decision === "allow_similar", true);
      ctx.ensureRunningPoll();
    } catch (error) {
      const err = (
        /** @type {Error & { message?: string, code?: string }} */
        error
      );
      if (err?.code === "already_decided" || err?.code === "revision_conflict") {
        ctx.showToast(err?.message || tr3("overlay.errStateUpdated"), "error");
        await ctx.refreshAll(false, true);
      } else {
        ctx.showToast(err?.message || tr3("overlay.errOpFailed"), "error");
      }
    } finally {
      state.decidingIds.delete(item.id);
      ctx.renderAll();
    }
  }
  async function submitStopCall(callId) {
    if (!callId || state.stoppingCallIds.has(callId) || typeof transport.stopCall !== "function") return;
    state.stoppingCallIds.add(callId);
    ctx.renderAll();
    try {
      await transport.stopCall(callId);
      ctx.showToast(tr3("overlay.toastCmdStopped"));
      await ctx.refreshAll(false, true);
    } catch (error) {
      const err = (
        /** @type {Error & { message?: string }} */
        error
      );
      if (error?.code === "not_found" || error?.code === "already_finished") {
        await ctx.refreshAll(false, true);
      } else {
        ctx.showToast(err?.message || tr3("overlay.errStopCmdFailed"), "error");
      }
    } finally {
      state.stoppingCallIds.delete(callId);
      ctx.renderAll();
    }
  }
  function renderDiffBlock(diffText) {
    const pre = el("pre", { class: "gb-diff-pre", tabindex: "0" });
    for (const line of diffText.split("\n")) {
      let kind = "ctx";
      if (line.startsWith("@@")) kind = "hunk";
      else if (line.startsWith("+") && !line.startsWith("+++")) kind = "add";
      else if (line.startsWith("-") && !line.startsWith("---")) kind = "del";
      pre.append(el("span", { class: "gb-diff-line", "data-kind": kind, text: line }));
    }
    return el("div", { class: "gb-diff-box" }, [pre]);
  }
  function renderApprovalCard() {
    const queue = activeApprovals();
    if (queue.length === 0 || state.cardMinimized) {
      state.lastAnimatedApprovalId = null;
      return null;
    }
    if (state.approvalIndex >= queue.length) state.approvalIndex = 0;
    const item = queue[state.approvalIndex];
    const busy = state.decidingIds.has(item.id);
    const highRisk = isHighRiskItem(item);
    const actionTitle = formatAction2(item.action, item.actionLabel);
    const shouldAnimateEnter = state.lastAnimatedApprovalId !== item.id;
    state.lastAnimatedApprovalId = item.id;
    const durMs = item.status === "running" ? 3400 : 5600;
    const delayStr = `-${(performance.now() % durMs / 1e3).toFixed(3)}s`;
    const haloOrbit = el("div", { class: "gb-approval-orbit" });
    haloOrbit.style.animationDelay = delayStr;
    const ringOrbit = el("div", { class: "gb-approval-orbit" });
    ringOrbit.style.animationDelay = delayStr;
    const inner = el("div", { class: "gb-approval-body" });
    const card = el(
      "section",
      {
        class: "gb-approval",
        "data-risk": highRisk ? "high" : "normal",
        "data-status": item.status,
        "data-animate": String(shouldAnimateEnter),
        role: "region",
        "aria-label": tr3("overlay.approvalAria", { title: actionTitle })
      },
      [
        el("div", { class: "gb-approval-halo", "aria-hidden": "true" }, [haloOrbit]),
        el("div", { class: "gb-approval-ring", "aria-hidden": "true" }, [ringOrbit]),
        inner
      ]
    );
    const headRight = el("div", { class: "gb-apr-right" });
    const remainSec = Math.ceil((Date.parse(item.expiresAt) - Date.now()) / 1e3);
    if (item.status === "pending" && Number.isFinite(remainSec) && remainSec <= 60) {
      headRight.append(
        el("span", {
          class: "gb-chip",
          "data-tone": "warn",
          "data-countdown-for": item.id,
          "data-expires-at": item.expiresAt,
          text: formatRemaining(item.expiresAt)
        })
      );
    }
    if (queue.length > 1) {
      const prevBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.prevItem"), "aria-label": tr3("overlay.prevItem") }, [
        svgIcon("chevLeft", 13)
      ]);
      prevBtn.addEventListener("click", () => {
        state.approvalIndex = (state.approvalIndex - 1 + queue.length) % queue.length;
        ctx.renderTop();
      });
      const nextBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.nextItem"), "aria-label": tr3("overlay.nextItem") }, [
        svgIcon("chevRight", 13)
      ]);
      nextBtn.addEventListener("click", () => {
        state.approvalIndex = (state.approvalIndex + 1) % queue.length;
        ctx.renderTop();
      });
      headRight.append(
        el("div", { class: "gb-pager" }, [
          prevBtn,
          el("span", { class: "gb-pager-num", text: `${state.approvalIndex + 1}/${queue.length}` }),
          nextBtn
        ])
      );
    }
    const collapseBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.collapse"), "aria-label": tr3("overlay.collapse") }, [
      svgIcon("minus", 14)
    ]);
    collapseBtn.addEventListener("click", () => {
      state.cardMinimized = true;
      ctx.renderAll();
    });
    headRight.append(collapseBtn);
    const isRunning = item.status === "running";
    inner.append(
      el("div", { class: "gb-apr-head" }, [
        el("div", { class: "gb-apr-title-wrap" }, [
          el("span", { class: "gb-icon-badge", "data-tone": highRisk ? "danger" : "cobalt" }, [
            svgIcon(actionIconName(item.action), 13)
          ]),
          el("h3", {
            class: "gb-apr-title",
            text: isRunning ? tr3("overlay.approvalRunning", { title: actionTitle }) : tr3("overlay.approvalAsk", { title: actionTitle })
          })
        ]),
        headRight
      ])
    );
    const cmdBox = el("div", { class: "gb-cmd-box" });
    if (typeof item.command === "string" && item.command.trim()) {
      cmdBox.append(
        el("div", { class: "gb-cmd-code" }, [
          el("span", { class: "gb-cmd-prompt", text: "$", "aria-hidden": "true" }),
          el("span", { text: item.command })
        ])
      );
      if (item.cwd) {
        cmdBox.append(el("div", { class: "gb-cmd-cwd", text: tr3("overlay.cmdCwd", { cwd: item.cwd }) }));
      }
    } else {
      const targetLine = Array.isArray(item.targets) && item.targets.length > 0 ? item.targets.join("  ·  ") : item.action;
      cmdBox.append(el("div", { class: "gb-cmd-path", text: targetLine }));
    }
    if (item.impact) cmdBox.append(el("p", { class: "gb-cmd-impact", text: item.impact }));
    inner.append(cmdBox);
    const diffOpen = Boolean(item.diff) && state.diffExpandedIds.has(item.id);
    if (diffOpen) inner.append(renderDiffBlock(item.diff));
    const leftFoot = el("div", { class: "gb-apr-left" });
    if (item.diff) {
      const stat = summarizeDiff(item.diff);
      const chev = svgIcon("chevRight", 12, "gb-chev");
      chev.setAttribute("data-open", String(diffOpen));
      const diffBtn = el(
        "button",
        {
          type: "button",
          class: "gb-link-btn",
          "aria-expanded": String(diffOpen)
        },
        [
          el("span", { text: diffOpen ? tr3("overlay.hideDiff") : tr3("overlay.viewDiff", { add: stat.add, del: stat.del }) }),
          chev
        ]
      );
      diffBtn.addEventListener("click", () => {
        if (diffOpen) state.diffExpandedIds.delete(item.id);
        else state.diffExpandedIds.add(item.id);
        ctx.renderTop();
      });
      leftFoot.append(diffBtn);
    }
    if (isRunning) {
      const stoppableActive = (state.dashboard?.activeCalls ?? []).find((c) => c?.stoppable && c.approvalId === item.id);
      const runningControls = [
        el("div", { class: "gb-running-inline", role: "status", "aria-live": "polite" }, [
          el("span", { class: "gb-spinner", "aria-hidden": "true" }),
          el("span", { text: tr3("overlay.runningBadge") })
        ])
      ];
      if (stoppableActive && typeof transport.stopCall === "function") {
        const stopping = state.stoppingCallIds.has(stoppableActive.id);
        const stopBtn = el("button", {
          type: "button",
          class: "gb-btn-danger",
          disabled: stopping,
          title: tr3("overlay.stopCmdTitle"),
          text: stopping ? tr3("overlay.stopping") : tr3("overlay.stop")
        });
        stopBtn.addEventListener("click", (event) => {
          if (!ctx.isTrustedClick(event)) return;
          submitStopCall(stoppableActive.id);
        });
        runningControls.push(stopBtn);
      }
      inner.append(
        el("div", { class: "gb-apr-foot" }, [
          leftFoot,
          el("div", { class: "gb-apr-actions" }, runningControls)
        ])
      );
      return card;
    }
    const allowOnceBtn = el("button", {
      type: "button",
      class: "gb-btn-primary",
      disabled: busy,
      text: busy ? tr3("overlay.processing") : tr3("overlay.allowOnce")
    });
    allowOnceBtn.addEventListener("click", (event) => {
      if (!ctx.isTrustedClick(event)) return;
      submitDecision(item, "allow_once");
    });
    const rawAllowOpts = Array.isArray(item.allowOptions) ? item.allowOptions.filter((o) => o && typeof o.decision === "string" && typeof o.label === "string") : [];
    let allowMultiControl;
    if (rawAllowOpts.length >= 2) {
      const savedChoice = state.allowChoiceById.get(item.id);
      const selectedOpt = rawAllowOpts.find((o) => o.decision === savedChoice) || rawAllowOpts[0];
      const menuOpen = state.allowMenuItemId === item.id;
      const splitMain = el("button", {
        type: "button",
        class: "gb-split-main",
        disabled: busy,
        title: selectedOpt.hint || selectedOpt.label,
        "data-decision": selectedOpt.decision,
        text: selectedOpt.label
      });
      splitMain.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        submitDecision(item, selectedOpt.decision);
      });
      const splitCaret = el(
        "button",
        {
          type: "button",
          class: "gb-split-caret",
          disabled: busy,
          title: tr3("overlay.allowScopeTitle"),
          "aria-label": tr3("overlay.allowScopeAria"),
          "aria-haspopup": "menu",
          "aria-expanded": String(menuOpen)
        },
        [svgIcon("chevRight", 11)]
      );
      splitCaret.addEventListener("click", (ev) => {
        if (!ctx.isTrustedClick(ev)) return;
        ev.stopPropagation();
        state.allowMenuItemId = menuOpen ? null : item.id;
        ctx.renderTop();
      });
      const splitWrap = el("div", { class: "gb-split-wrap" }, [
        el("div", { class: "gb-split-btn" }, [splitMain, splitCaret])
      ]);
      if (menuOpen) {
        const menu = el("div", { class: "gb-split-menu", role: "menu", "aria-label": tr3("overlay.allowScopeMenuAria") });
        for (const opt of rawAllowOpts) {
          const picked = opt.decision === selectedOpt.decision;
          const optBtn = el(
            "button",
            {
              type: "button",
              class: "gb-split-opt",
              role: "menuitemradio",
              "aria-checked": String(picked),
              "data-decision": opt.decision
            },
            [
              el("span", { class: "gb-split-opt-body" }, [
                el("span", { class: "gb-split-opt-title", text: opt.label }),
                opt.hint ? el("span", { class: "gb-split-opt-hint", text: opt.hint }) : null
              ]),
              picked ? el("span", { class: "gb-split-check", "aria-hidden": "true" }, [svgIcon("check", 12)]) : null
            ]
          );
          optBtn.addEventListener("click", (ev) => {
            if (!ctx.isTrustedClick(ev)) return;
            ev.stopPropagation();
            state.allowChoiceById.set(item.id, opt.decision);
            state.allowMenuItemId = null;
            ctx.renderTop();
          });
          menu.append(optBtn);
        }
        splitWrap.append(menu);
      }
      allowMultiControl = splitWrap;
    } else if (rawAllowOpts.length === 1) {
      const onlyOpt = rawAllowOpts[0];
      allowMultiControl = el("button", {
        type: "button",
        class: "gb-btn-tonal",
        disabled: busy,
        title: onlyOpt.hint || onlyOpt.label,
        text: onlyOpt.label
      });
      allowMultiControl.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        submitDecision(item, onlyOpt.decision);
      });
    }
    const denyBtn = el("button", {
      type: "button",
      class: "gb-btn-danger",
      disabled: busy,
      text: tr3("overlay.deny")
    });
    denyBtn.addEventListener("click", (event) => {
      if (!ctx.isTrustedClick(event)) return;
      submitDecision(item, "deny");
    });
    inner.append(
      el("div", { class: "gb-apr-foot" }, [
        leftFoot,
        el("div", { class: "gb-apr-actions" }, [allowOnceBtn, allowMultiControl, denyBtn])
      ])
    );
    return card;
  }
  function renderWebConsentCard() {
    const queue = state.detectedConsentCards;
    if (queue.length === 0 || state.webCardMinimized) {
      state.lastAnimatedWebFp = null;
      return null;
    }
    if (state.webConsentIndex >= queue.length) state.webConsentIndex = 0;
    const cardData = queue[state.webConsentIndex];
    const highRisk = Boolean(cardData.risky);
    const shouldAnimateEnter = state.lastAnimatedWebFp !== cardData.fingerprint;
    state.lastAnimatedWebFp = cardData.fingerprint;
    const durMs = 5600;
    const delayStr = `-${(performance.now() % durMs / 1e3).toFixed(3)}s`;
    const haloOrbit = el("div", { class: "gb-approval-orbit" });
    haloOrbit.style.animationDelay = delayStr;
    const ringOrbit = el("div", { class: "gb-approval-orbit" });
    ringOrbit.style.animationDelay = delayStr;
    const inner = el("div", { class: "gb-approval-body" });
    const card = el(
      "section",
      {
        class: "gb-approval",
        "data-risk": highRisk ? "high" : "normal",
        "data-status": "pending",
        "data-animate": String(shouldAnimateEnter),
        role: "region",
        "aria-label": tr3("overlay.webConsentAria", { title: cardData.title })
      },
      [
        el("div", { class: "gb-approval-halo", "aria-hidden": "true" }, [haloOrbit]),
        el("div", { class: "gb-approval-ring", "aria-hidden": "true" }, [ringOrbit]),
        inner
      ]
    );
    const headRight = el("div", { class: "gb-apr-right" }, [
      el("span", { class: "gb-chip", "data-tone": highRisk ? "danger" : "warn", text: tr3("overlay.webConsentBadge") })
    ]);
    if (queue.length > 1) {
      const prevBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.prevItem"), "aria-label": tr3("overlay.prevItem") }, [
        svgIcon("chevLeft", 13)
      ]);
      prevBtn.addEventListener("click", () => {
        state.webConsentIndex = (state.webConsentIndex - 1 + queue.length) % queue.length;
        ctx.renderTop();
      });
      const nextBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.nextItem"), "aria-label": tr3("overlay.nextItem") }, [
        svgIcon("chevRight", 13)
      ]);
      nextBtn.addEventListener("click", () => {
        state.webConsentIndex = (state.webConsentIndex + 1) % queue.length;
        ctx.renderTop();
      });
      headRight.append(
        el("div", { class: "gb-pager" }, [
          prevBtn,
          el("span", { class: "gb-pager-num", text: `${state.webConsentIndex + 1}/${queue.length}` }),
          nextBtn
        ])
      );
    }
    const collapseBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.collapse"), "aria-label": tr3("overlay.collapse") }, [
      svgIcon("minus", 14)
    ]);
    collapseBtn.addEventListener("click", () => {
      state.webCardMinimized = true;
      ctx.renderTop();
      ctx.renderBottom();
    });
    headRight.append(collapseBtn);
    inner.append(
      el("div", { class: "gb-apr-head" }, [
        el("div", { class: "gb-apr-title-wrap" }, [
          el("span", { class: "gb-icon-badge", "data-tone": highRisk ? "danger" : "cobalt" }, [
            svgIcon(highRisk ? "alert" : "cloud", 13)
          ]),
          el("h3", { class: "gb-apr-title", text: cardData.title })
        ]),
        headRight
      ])
    );
    const cmdBox = el("div", { class: "gb-cmd-box" });
    if (cardData.source) {
      cmdBox.append(el("div", { class: "gb-cmd-path", text: cardData.source }));
    }
    const subText = cardData.detailText || tr3("overlay.webConsentFallbackBody");
    cmdBox.append(el("p", { class: "gb-cmd-impact", text: subText }));
    inner.append(cmdBox);
    const hostEl = cardData.hideEl || cardData.cardEl;
    const isRevealed = Boolean(hostEl && state.revealedCardEls.has(hostEl));
    const leftFoot = el("div", { class: "gb-apr-left" });
    const locateBtn = el("button", {
      type: "button",
      class: "gb-link-btn",
      text: isRevealed ? tr3("overlay.webConsentHideOrig") : tr3("overlay.webConsentShowOrig")
    });
    locateBtn.addEventListener("click", () => {
      if (!hostEl) return;
      if (state.revealedCardEls.has(hostEl)) {
        state.revealedCardEls.delete(hostEl);
        ctx.syncHijackedCards(state.detectedConsentCards);
      } else {
        state.revealedCardEls.add(hostEl);
        ctx.syncHijackedCards(state.detectedConsentCards);
        hostEl.scrollIntoView?.({ behavior: "smooth", block: "center" });
      }
      ctx.renderTop();
    });
    leftFoot.append(locateBtn);
    const actions = el("div", { class: "gb-apr-actions" });
    if (cardData.buttons.onceEl || cardData.buttons.unspecifiedEl) {
      const onceBtn = el("button", {
        type: "button",
        class: "gb-btn-primary",
        text: cardData.buttons.onceEl ? tr3("overlay.allowOnce") : tr3("overlay.webConsentAllow")
      });
      onceBtn.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        ctx.actOnWebConsentCard(cardData, "once");
      });
      actions.append(onceBtn);
    }
    if (cardData.buttons.persistentEl) {
      const persistBtn = el("button", {
        type: "button",
        class: "gb-btn-tonal",
        text: tr3("overlay.webConsentAlwaysAllow")
      });
      persistBtn.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        ctx.actOnWebConsentCard(cardData, "persistent");
      });
      actions.append(persistBtn);
    }
    if (cardData.buttons.denyEl) {
      const denyBtn = el("button", {
        type: "button",
        class: "gb-btn-danger",
        text: tr3("overlay.deny")
      });
      denyBtn.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        ctx.actOnWebConsentCard(cardData, "deny");
      });
      actions.append(denyBtn);
    }
    inner.append(el("div", { class: "gb-apr-foot" }, [leftFoot, actions]));
    return card;
  }
  function renderConnectorPickerCard() {
    const picker = state.connectorPicker;
    if (!picker) return null;
    const closeBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr3("overlay.closeEsc"), "aria-label": tr3("overlay.close") }, [
      svgIcon("close", 14)
    ]);
    closeBtn.addEventListener("click", () => {
      state.connectorPicker = null;
      ctx.renderAll();
    });
    const card = el("div", { class: "gb-connector-picker", "data-card": "connector-picker" }, [
      el("div", { class: "gb-connector-picker-head" }, [
        el("span", { class: "gb-connector-picker-title" }, [
          svgIcon("plug", 14),
          el("span", {
            text: picker.candidates.length > 0 ? tr3("overlay.pickerSelectTitle") : tr3("overlay.pickerVerifyTitle")
          })
        ]),
        closeBtn
      ])
    ]);
    if (picker.error) {
      card.append(el("p", { class: "gb-connector-picker-sub", style: "color:var(--warn);", text: picker.error }));
    } else {
      card.append(
        el("p", {
          class: "gb-connector-picker-sub",
          text: tr3("overlay.pickerDesc")
        })
      );
    }
    if (picker.candidates.length > 0) {
      const chips = el("div", { class: "gb-connector-chips" });
      for (const name of picker.candidates) {
        const chipBtn = el("button", {
          type: "button",
          class: "gb-connector-chip",
          "data-connector-choice": name,
          text: name
        });
        chipBtn.addEventListener("click", () => {
          ctx.setConnectorName(name);
          ctx.triggerActivateConnector(name);
        });
        chips.append(chipBtn);
      }
      card.append(chips);
    }
    const input = (
      /** @type {HTMLInputElement} */
      el("input", {
        type: "text",
        class: "gb-ws-input",
        value: picker.draft ?? ctx.effectiveConnectorName(),
        placeholder: tr3("overlay.pickerPlaceholder", { name: ctx.defaultConnectorName }),
        "aria-label": tr3("overlay.pickerAria"),
        "data-field": "connector-picker-name"
      })
    );
    input.addEventListener("input", () => {
      if (state.connectorPicker) state.connectorPicker.draft = input.value;
    });
    const applyCustom = () => {
      const next = normalizeConnectorName(input.value);
      ctx.setConnectorName(next);
      ctx.triggerActivateConnector(ctx.effectiveConnectorName());
    };
    input.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        applyCustom();
      }
    });
    const confirmBtn = el("button", {
      type: "button",
      class: "gb-btn-primary",
      "data-action": "confirm-connector-name",
      text: tr3("overlay.pickerSaveActivate")
    });
    confirmBtn.addEventListener("click", applyCustom);
    card.append(el("div", { class: "gb-connector-inline-form" }, [input, confirmBtn]));
    return card;
  }
  return {
    activeApprovals,
    submitDecision,
    submitStopCall,
    renderApprovalCard,
    renderWebConsentCard,
    renderConnectorPickerCard
  };
}

// src/overlay/dom_probe.js
import { scanGeminiConsentCards } from "./consent_detector.js";
import { t as tr4 } from "./i18n.js";

// src/overlay/overlay_bus.js
var TRI_OPTIONS = [
  { value: "allow", labelKey: "overlay.tri.allow" },
  { value: "ask", labelKey: "overlay.tri.ask" },
  { value: "deny", labelKey: "overlay.tri.deny" }
];
var STATUS_META = {
  pending: { labelKey: "overlay.status.pending", tone: "cobalt" },
  approved: { labelKey: "overlay.status.approved", tone: "ok" },
  running: { labelKey: "overlay.status.running", tone: "cobalt" },
  succeeded: { labelKey: "overlay.status.succeeded", tone: "ok" },
  failed: { labelKey: "overlay.status.failed", tone: "danger" },
  denied: { labelKey: "overlay.status.denied", tone: "danger" },
  cancelled: { labelKey: "overlay.status.cancelled", tone: "neutral" },
  interrupted: { labelKey: "overlay.status.interrupted", tone: "neutral" },
  expired: { labelKey: "overlay.status.expired", tone: "neutral" },
  stale: { labelKey: "overlay.status.stale", tone: "neutral" }
};
var OWNER_NOTE_STATUS_META = {
  queued: { labelKey: "overlay.noteStatus.queued", tone: "cobalt" },
  unassigned: { labelKey: "overlay.noteStatus.unassigned", tone: "warn" },
  delivered: { labelKey: "overlay.noteStatus.delivered", tone: "ok" },
  cancelled: { labelKey: "overlay.noteStatus.cancelled", tone: "neutral" },
  expired: { labelKey: "overlay.noteStatus.expired", tone: "neutral" }
};
var SESSION_MODE_OPTIONS = [
  { value: "inherit", labelKey: "overlay.sessionMode.inherit" },
  { value: "readonly", labelKey: "overlay.sessionMode.readonly" },
  { value: "ask", labelKey: "overlay.sessionMode.ask" },
  { value: "disabled", labelKey: "overlay.sessionMode.disabled" }
];
var SESSION_MODE_BADGE_KEYS = {
  readonly: "overlay.sessionBadge.readonly",
  ask: "overlay.sessionBadge.ask",
  disabled: "overlay.sessionBadge.disabled"
};
var POLICY_LINKS = [
  {
    labelKey: "overlay.policyLinkApps",
    href: "https://developers.google.com/connected-apps/connected-apps-policy"
  },
  {
    labelKey: "overlay.policyLinkGuidelines",
    href: "https://support.google.com/gemini/answer/18481641"
  }
];
var SHUTTLE_Z = 2147483e3;
var DOCK_HANDOFF_KEY = "axon_web_bridge_dock_handoff_v1";
var ACTIVATED_PATHS_KEY = "axon_web_bridge_activated_paths_v1";
var DEACTIVATED_PATHS_KEY = "axon_web_bridge_deactivated_paths_v1";
var DISMISSED_UPDATE_KEY = "axon_web_bridge_dismissed_update_v1";
var ACTIVATE_MORPH_MS = 1150;
var RECENT_CALL_FADE_MS = 1200;
var CONSENT_CARD_SELECTOR = "remy-confirmation-card-v2, remy-confirmation-card, [data-preview-consent-card]";
var MAX_INSTANT_CONSENT_CHECKS = 24;
function createOverlayBus() {
  const target = new EventTarget();
  return {
    on(type, handler) {
      const listener = (ev) => handler(
        /** @type {CustomEvent} */
        ev.detail
      );
      target.addEventListener(type, listener);
      return () => target.removeEventListener(type, listener);
    },
    emit(type, detail) {
      target.dispatchEvent(new CustomEvent(type, { detail }));
    }
  };
}
function createOverlayState(theme = "dark") {
  return {
    theme,
    dashboard: null,
    transportError: null,
    approvals: [],
    activities: [],
    activityNextCursor: null,
    loading: false,
    loadingMoreActivity: false,
    approvalIndex: 0,
    lastAnimatedApprovalId: null,
    cardMinimized: false,
    webConsentIndex: 0,
    webCardMinimized: false,
    lastAnimatedWebFp: null,
    diffExpandedIds: /* @__PURE__ */ new Set(),
    decidingIds: /* @__PURE__ */ new Set(),
    stoppingCallIds: /* @__PURE__ */ new Set(),
    allowChoiceById: /* @__PURE__ */ new Map(),
    allowMenuItemId: null,
    drawerTab: null,
    moreSettingsOpen: false,
    projectMenuOpen: false,
    islandExpanded: false,
    noteDraft: "",
    noteMode: "note",
    noteScope: "session",
    noteCid: "*",
    noteSubmitting: false,
    cancellingNoteIds: /* @__PURE__ */ new Set(),
    sessionModeSaving: false,
    lastAnimatedDrawerTab: null,
    riskConfirm: null,
    workspaceAddForm: null,
    removingProjectConfirmId: null,
    removingProjectId: null,
    selectedConnectionId: "",
    selectedProjectId: "",
    policyDraft: null,
    policyBaseline: null,
    policyRevision: 0,
    policyDirty: false,
    policySaveState: "idle",
    policySaveMessage: "",
    policySaveCode: null,
    expandedLogIds: /* @__PURE__ */ new Set(),
    skipWebConsent: false,
    connectorName: "",
    connectorNameDraft: "",
    activatingConnector: false,
    connectorDraftActive: false,
    activatedChatPaths: /* @__PURE__ */ new Set(),
    deactivatedChatPaths: /* @__PURE__ */ new Set(),
    pendingHomeActivatedAt: 0,
    connectorPicker: null,
    detectedConsentCards: [],
    handledCardEls: /* @__PURE__ */ new WeakSet(),
    revealedCardEls: /* @__PURE__ */ new WeakSet(),
    handledFingerprints: /* @__PURE__ */ new Map(),
    activitySeeded: false,
    seenActivityIds: /* @__PURE__ */ new Set(),
    lastToolCallSeeded: false,
    seenToolCallIds: /* @__PURE__ */ new Set(),
    recentMcpCall: null,
    domMcpCalling: false,
    glowActiveSince: 0,
    lastGlowMeta: null,
    glowFade: null,
    activateMorph: null,
    noteCountDisplay: null,
    noteCountTone: "cobalt",
    noteCountTickAt: 0,
    dotAbsorbUntil: 0,
    updateInfo: null,
    updateChecking: false,
    dismissedUpdateVersion: "",
    toast: null
  };
}

// src/overlay/dom_probe.js
function findComposerPill(rootDoc) {
  const explicit = rootDoc.querySelector("[data-axon-composer]");
  if (explicit) return { pill: explicit, explicit: true };
  const preferLowest = !/^\/(?:u\/\d+\/)?(?:app\/?)?$/.test(location.pathname || "/");
  const maxW = Math.min(window.innerWidth * 0.94, 1e3);
  for (const sel of ["input-area-v2", ".text-input-field"]) {
    let best = null;
    let bestBottom = -Infinity;
    for (const found of rootDoc.querySelectorAll(sel)) {
      const rect = found.getBoundingClientRect();
      if (isVisibleRect(rect, 220, 34) && rect.width <= maxW) {
        if (!preferLowest) return { pill: found, explicit: false };
        if (rect.bottom > bestBottom) {
          bestBottom = rect.bottom;
          best = found;
        }
      }
    }
    if (best) return { pill: best, explicit: false };
  }
  const boxes = [...rootDoc.querySelectorAll('rich-textarea, [contenteditable="true"][role="textbox"], textarea')];
  for (const box of boxes) {
    const aria = (box.getAttribute("aria-label") || "").toLowerCase();
    if (aria.includes("搜索") || aria.includes("search")) continue;
    const r = box.getBoundingClientRect();
    if (!isVisibleRect(r, 150, 20)) continue;
    let best = box;
    let cur = box.parentElement;
    for (let depth = 0; depth < 6 && cur && cur !== rootDoc.body; depth++) {
      const tag = cur.tagName.toLowerCase();
      if (tag === "input-container" || cur.classList?.contains("input-area-container")) break;
      const cr = cur.getBoundingClientRect();
      if (cr.width > Math.min(window.innerWidth * 0.92, 980) || cr.height > 260) break;
      if (cr.width >= 220 && cr.height >= 34) best = cur;
      cur = cur.parentElement;
    }
    return { pill: best, explicit: false };
  }
  return null;
}
function findModesInfo(rootDoc, pillRect) {
  const explicit = rootDoc.querySelector("[data-axon-modes]");
  if (explicit) {
    const btns = [...explicit.querySelectorAll("button")].filter((b) => !b.hasAttribute("data-gb-bridge-mode-btn"));
    const refBtn = btns.find((b) => /^(task|任务)$/i.test(buttonCleanText(b))) || btns[btns.length - 1] || null;
    return { container: explicit, insertAfter: refBtn, refBtn };
  }
  const candidates = [...rootDoc.querySelectorAll('button, [role="tab"], [role="button"], [role="radio"]')];
  const chatBtns = [];
  const taskBtns = [];
  for (const b of candidates) {
    if (b.hasAttribute("data-gb-bridge-mode-btn")) continue;
    const rect = b.getBoundingClientRect();
    if (!isVisibleRect(rect, 24, 18)) continue;
    if (pillRect && (rect.top < pillRect.bottom - 16 || rect.top > pillRect.bottom + 180)) continue;
    const text = buttonCleanText(b);
    const aria = (b.getAttribute("aria-label") || "").trim();
    if (/^(chat|对话)$/i.test(text) || /^(chat|对话)$/i.test(aria)) chatBtns.push({ el: b, rect });
    else if (/^(task|任务)$/i.test(text) || /^(task|任务)$/i.test(aria)) taskBtns.push({ el: b, rect });
  }
  for (const c of chatBtns) {
    for (const t of taskBtns) {
      if (Math.abs(c.rect.top - t.rect.top) > 28) continue;
      if (Math.abs(c.rect.left - t.rect.left) > 320) continue;
      const ancestors = [];
      let p = c.el.parentElement;
      for (let i = 0; i < 4 && p && p !== rootDoc.body; i++) {
        ancestors.push(p);
        p = p.parentElement;
      }
      let cur = t.el;
      while (cur && cur !== rootDoc.body) {
        if (cur.parentElement && ancestors.includes(cur.parentElement)) {
          return { container: cur.parentElement, insertAfter: cur, refBtn: t.el };
        }
        cur = cur.parentElement;
      }
    }
  }
  return null;
}
function detectPageTheme(doc) {
  const bg = getComputedStyle(doc.body || doc.documentElement).backgroundColor || "";
  const m = bg.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i);
  if (!m) return null;
  const lum = 0.2126 * Number(m[1]) + 0.7152 * Number(m[2]) + 0.0722 * Number(m[3]);
  return lum > 160 ? "light" : "dark";
}
function computeSafeZIndex(doc) {
  const overlay = doc.querySelector(".cdk-overlay-container");
  if (overlay) {
    const z = parseInt(getComputedStyle(overlay).zIndex, 10);
    if (Number.isFinite(z) && z > 20) {
      return Math.max(10, z - 8);
    }
  }
  return 992;
}
function saveDockHandoff(rect, isHome) {
  if (!rect || !Number.isFinite(rect.top) || !Number.isFinite(rect.width) || rect.width < 110) return;
  try {
    sessionStorage.setItem(
      DOCK_HANDOFF_KEY,
      JSON.stringify({
        left: Math.round(rect.left),
        top: Math.round(rect.top),
        width: Math.round(rect.width),
        isHome: Boolean(isHome),
        ts: Date.now()
      })
    );
  } catch {
  }
}
function consumeDockHandoff(currentIsHome) {
  try {
    const raw = sessionStorage.getItem(DOCK_HANDOFF_KEY);
    if (!raw) return null;
    sessionStorage.removeItem(DOCK_HANDOFF_KEY);
    const saved = JSON.parse(raw);
    if (!saved || typeof saved !== "object") return null;
    if (Date.now() - Number(saved.ts || 0) > 2500) return null;
    if (Boolean(saved.isHome) === Boolean(currentIsHome)) return null;
    if (!Number.isFinite(saved.left) || !Number.isFinite(saved.top) || !Number.isFinite(saved.width)) return null;
    if (saved.width < 110) return null;
    return { left: saved.left, top: saved.top, width: saved.width, isHome: Boolean(saved.isHome) };
  } catch {
    return null;
  }
}
function hasVisibleChatTurn(doc) {
  const turns = doc.querySelectorAll("user-query, model-response");
  if (!turns || turns.length === 0) return false;
  for (const node of turns) {
    if (!node.isConnected) continue;
    const cs = typeof getComputedStyle === "function" ? getComputedStyle(node) : null;
    if (cs && (cs.display === "none" || cs.visibility === "hidden" || cs.opacity === "0")) continue;
    if (typeof node.getBoundingClientRect === "function") {
      const r = node.getBoundingClientRect();
      if (r && (r.width > 0 || r.height > 0)) return true;
      if (!cs) return true;
      continue;
    }
    return true;
  }
  return false;
}
function isHomePage(doc, modes) {
  if (!isHomeUrlPath(location.pathname || "/")) return false;
  if (modes) return true;
  return !hasVisibleChatTurn(doc);
}
function estimateMainCenterX(doc, vw) {
  for (const sel of ["bard-sidenav", "side-navigation-v2", "mat-sidenav"]) {
    const nav = doc.querySelector(sel);
    if (!nav) continue;
    const r = nav.getBoundingClientRect();
    if (r.width >= 48 && r.width < vw * 0.45 && r.left <= 8 && r.right > 40) {
      return (r.right + vw) / 2;
    }
  }
  return vw / 2;
}
function findChatScroller(doc) {
  for (const sel of [
    'infinite-scroller[data-test-id="chat-history-container"]',
    "infinite-scroller.chat-history",
    "chat-window-content infinite-scroller"
  ]) {
    const found = doc.querySelector(sel);
    if (found && found.clientHeight >= 160) return found;
  }
  const root = doc.querySelector("chat-window, main") || doc.body;
  let best = null;
  let bestArea = 0;
  for (const node of root.querySelectorAll("infinite-scroller, [class*='chat-history'], [class*='scroll']")) {
    const r = node.getBoundingClientRect();
    if (r.width < 320 || r.height < 180) continue;
    const oy = getComputedStyle(node).overflowY;
    if (oy !== "auto" && oy !== "scroll") continue;
    const area = r.width * r.height;
    if (area > bestArea) {
      bestArea = area;
      best = node;
    }
  }
  return best;
}
function findHomeHeadingEl(doc, pillRect) {
  if (!pillRect) return null;
  const headings = doc.querySelectorAll('h1, [role="heading"]');
  let best = null;
  let bestTop = Infinity;
  for (const h of headings) {
    const r = h.getBoundingClientRect();
    if (!isVisibleRect(r, 80, 20)) continue;
    if (r.bottom > pillRect.top + 8 || r.top < Math.max(40, pillRect.top - 240)) continue;
    if (r.right < pillRect.left || r.left > pillRect.right) continue;
    if (r.top < bestTop) {
      bestTop = r.top;
      best = h;
    }
  }
  return best;
}
function pickAutoWebConsentButton(buttons) {
  return buttons?.persistentEl || buttons?.unspecifiedEl || buttons?.onceEl || null;
}
function normalizeConsentSource(text) {
  return String(text ?? "").trim().toLowerCase().replace(/\s+/g, " ");
}
var GEM_BANNER_CMD_SOURCES = /* @__PURE__ */ new Set(["运行命令", "run command"]);
var TRANSFER_CMD_TOOL_RE = /\b(?:curl|wget)\b/i;
var TRANSFER_CMD_DANGER_RE = /\|\s*(?:sh|bash|zsh|dash|ksh|fish|python3?|perl|ruby|node)\b|\b(?:rm\s+-[a-z]*r[a-z]*f|rm\s+-[a-z]*f[a-z]*r|sudo|mkfs|dd\s+if=|chmod\s+\+x|eval)\b/i;
var TRANSFER_TICKET_PATH_RE = /^\/(?:upload|download)\/[A-Za-z0-9._~-]{8,}$/;
function normalizeBridgeOrigin(rawOrigin) {
  if (typeof rawOrigin !== "string" || !rawOrigin.trim()) return "";
  try {
    const parsed = new URL(rawOrigin.trim());
    if (parsed.protocol === "https:") return parsed.origin;
    if (parsed.protocol === "http:" && (parsed.hostname === "127.0.0.1" || parsed.hostname === "localhost" || parsed.hostname === "[::1]")) {
      return parsed.origin;
    }
    return "";
  } catch {
    return "";
  }
}
function isBridgeTransferCommandCard(card, bridgeOrigin) {
  if (!card?.isGemBanner) return false;
  const source = normalizeConsentSource(card.source);
  if (!GEM_BANNER_CMD_SOURCES.has(source)) return false;
  const expectedOrigin = normalizeBridgeOrigin(bridgeOrigin);
  if (!expectedOrigin) return false;
  const cmd = String(card.commandText || card.detailText || "").trim();
  if (!cmd || !TRANSFER_CMD_TOOL_RE.test(cmd) || TRANSFER_CMD_DANGER_RE.test(cmd)) return false;
  const stripped = cmd.replace(/(?:^|\s)(?:-A|--user-agent)(?:\s+|=)(?:'[^']*'|"[^"]*")/gi, " ").replace(/\bsed\s+(?:-[a-zA-Z]+\s+)*(?:'[^']*'|"[^"]*")/g, " ");
  const urls = stripped.match(/https?:\/\/[^\s"'`<>|;)]+/gi) || [];
  if (urls.length === 0) return false;
  for (const rawUrl of urls) {
    try {
      const parsed = new URL(rawUrl);
      if (parsed.origin !== expectedOrigin) return false;
      if (!TRANSFER_TICKET_PATH_RE.test(parsed.pathname)) return false;
    } catch {
      return false;
    }
  }
  return true;
}
function isBridgeConsentCard(card, allowedNames = [], options = {}) {
  if (!card) return false;
  const source = normalizeConsentSource(card.source);
  if (!source) return false;
  if (isBridgeTransferCommandCard(card, options?.bridgeOrigin || "")) return true;
  const allowed = (Array.isArray(allowedNames) ? allowedNames : [allowedNames]).map(normalizeConsentSource).filter(Boolean);
  return allowed.length > 0 && allowed.includes(source);
}
var USER_MESSAGE_SELECTOR = 'user-query, user-query-content, .user-query-container, .query-text, .msg-user, [data-message-author-role="user"]';
var MODEL_REPLY_SELECTOR = 'model-response, message-content, .model-response-text, .msg-model, [data-message-author-role="model"], [data-message-author-role="assistant"]';
function isCodeInModelReply(codeEl) {
  if (!codeEl || typeof codeEl.closest !== "function") return false;
  if (codeEl.closest(USER_MESSAGE_SELECTOR)) return false;
  return Boolean(codeEl.closest(MODEL_REPLY_SELECTOR));
}
var POSIX_ROOT_PREFIX_RE = /^\/(home|mnt|Users|tmp|var|opt|srv|media|run|workspace|workspaces|projects|data|etc|usr|root|Volumes)\//;
var WINDOWS_ABS_PATH_RE = /^[a-zA-Z]:[\\/][^<>:"|?*\r\n]+$/;
var URL_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:(?:\/\/|mailto:|data:)/i;
var SHELL_META_RE = /[|&;<>`$]/;
var LINE_SUFFIX_RE = /(?::\d+(?:[-:]\d+)?|#L\d+(?:-L?\d+)?)$/;
var REL_FILE_EXT_RE = /\.[a-zA-Z0-9]{1,10}$/;
var KNOWN_ROOT_FILE_RE = /^(?:README|LICENSE|CHANGELOG|CONTRIBUTING|Makefile|Dockerfile|docker-compose|Gemfile|Procfile|SKILL|AGENTS|CLAUDE|GEMINI|package|package-lock|pnpm-lock|yarn|tsconfig|jsconfig|pyproject|Cargo|go|requirements|setup|manifest|project)(?:\.[a-zA-Z0-9._-]+)?$/i;
var BARE_FILE_NAME_RE = /^[a-zA-Z0-9._-]+\.(?:md|txt|json|jsonc|ya?ml|toml|ini|env|sh|ps1|bat|py|js|mjs|cjs|ts|tsx|jsx|css|scss|html|xml|svg|png|jpe?g|webp|gif|mp4|mov|mp3|wav|pdf|gd|tscn|tres|cfg|lock|sql|rs|go|java|c|cpp|h|hpp)$/i;
var REL_DIR_PREFIX_RE = /^(?:\.[\\/]|(?:src|docs|backend|frontend|extension|plugins|scripts|skills|tests?|assets|public|components|pages|lib|app|config|dist|out|build|packages|remotion-promo|voiceover)[\\/])/i;
var DOMAIN_LIKE_RE = /^(?:[a-z0-9-]+\.)+(?:com|org|net|io|dev|ai|app|gov|edu|cn|co|me|local|invalid|example)$/i;
function extractRevealParentDir(resolvedPath) {
  if (!resolvedPath || typeof resolvedPath !== "string") return "";
  const trimmed = resolvedPath.replace(/[\\/]+$/, "");
  if (!trimmed) return "";
  if (/[\\/]$/.test(resolvedPath)) return trimmed;
  const lastSlash = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (lastSlash <= 0) return "";
  const lastSeg = trimmed.slice(lastSlash + 1);
  if (!REL_FILE_EXT_RE.test(lastSeg) && !KNOWN_ROOT_FILE_RE.test(lastSeg)) return "";
  return trimmed.slice(0, lastSlash);
}
function extractRevealableLocalPath(rawText, { projects = [], hasWorkspace = false, parentDir = "" } = {}) {
  const trimmed = String(rawText ?? "").trim();
  if (!trimmed || trimmed.length > 512) return null;
  if (/[\r\n\t\0]/.test(trimmed)) return null;
  if (URL_SCHEME_RE.test(trimmed)) return null;
  if (SHELL_META_RE.test(trimmed)) return null;
  if (trimmed.startsWith("-") || trimmed.startsWith("//") || trimmed.startsWith("\\\\")) return null;
  const candidate = trimmed.replace(LINE_SUFFIX_RE, "");
  if (!candidate || candidate === "/" || candidate === "." || candidate === "..") return null;
  if (WINDOWS_ABS_PATH_RE.test(candidate)) {
    return candidate;
  }
  if (candidate.startsWith("/")) {
    const projectRoots = (Array.isArray(projects) ? projects : []).map((p) => String(p?.path ?? "").replace(/\/+$/, "")).filter((p) => p.startsWith("/") && p.length > 1);
    if (projectRoots.some((root) => candidate === root || candidate.startsWith(`${root}/`))) {
      return candidate;
    }
    if (POSIX_ROOT_PREFIX_RE.test(candidate)) {
      return candidate;
    }
    if (/^\/[^/\s]+\/[^/\s]+\.[a-zA-Z0-9]{1,10}$/.test(candidate)) {
      return candidate;
    }
    return null;
  }
  if (candidate.startsWith("../") || candidate.startsWith("..\\") || /(?:^|[\\/])\.\.(?:[\\/]|$)/.test(candidate)) {
    return null;
  }
  if (candidate.includes("://") || candidate.includes("()")) return null;
  const hasSep = candidate.includes("/") || candidate.includes("\\");
  if (hasSep) {
    if (!hasWorkspace) return null;
    if (/\s{2,}/.test(candidate)) return null;
    const segments = candidate.split(/[\\/]/).filter(Boolean);
    if (segments.length === 0) return null;
    const first = segments[0];
    const last = segments[segments.length - 1];
    if (/\s/.test(first) && !REL_FILE_EXT_RE.test(last)) return null;
    if (REL_FILE_EXT_RE.test(last) || candidate.endsWith("/") || candidate.endsWith("\\") || REL_DIR_PREFIX_RE.test(candidate)) {
      return candidate;
    }
    return null;
  }
  if (!/\s/.test(candidate) && !DOMAIN_LIKE_RE.test(candidate)) {
    const cleanParent = String(parentDir ?? "").trim().replace(/[\\/]+$/, "");
    if (cleanParent && (BARE_FILE_NAME_RE.test(candidate) || KNOWN_ROOT_FILE_RE.test(candidate))) {
      const sep = WINDOWS_ABS_PATH_RE.test(cleanParent) ? "\\" : "/";
      return `${cleanParent}${sep}${candidate}`;
    }
    if (hasWorkspace && KNOWN_ROOT_FILE_RE.test(candidate)) {
      return candidate;
    }
  }
  return null;
}
function isGeminiGenerating(doc) {
  for (const sel of [
    'button[aria-label*="Stop" i]',
    'button[aria-label*="停止"]',
    'model-response[aria-busy="true"]'
  ]) {
    const node = doc.querySelector(sel);
    if (node && isVisibleRect(node.getBoundingClientRect(), 8, 8)) return true;
  }
  return false;
}
function createDomProbeController(ctx) {
  const { state, transport, topHost, bottomHost } = ctx;
  function syncHijackedCards(cards) {
    const shouldHide = /* @__PURE__ */ new Set();
    for (const c of cards) {
      const hostEl = c.hideEl || c.cardEl;
      if (hostEl && hostEl.isConnected && !state.revealedCardEls.has(hostEl)) {
        shouldHide.add(hostEl);
      }
    }
    for (const elNode of document.querySelectorAll('[data-gb-hijacked="1"]')) {
      if (!shouldHide.has(elNode)) {
        elNode.removeAttribute("data-gb-hijacked");
      }
    }
    for (const hostEl of shouldHide) {
      if (hostEl.getAttribute("data-gb-hijacked") !== "1" && hostEl.getAttribute("data-gb-hijacked") !== "clicking") {
        hostEl.setAttribute("data-gb-hijacked", "1");
      }
    }
  }
  function safeClickHiddenCardButton(card, targetBtn) {
    const hostEl = card.hideEl || card.cardEl;
    const wasHidden = Boolean(hostEl && hostEl.getAttribute("data-gb-hijacked") === "1");
    if (hostEl) {
      hostEl.setAttribute("data-gb-hijacked", "clicking");
    }
    targetBtn.click();
    if (hostEl) {
      setTimeout(() => {
        if (hostEl.getAttribute("data-gb-hijacked") === "clicking") {
          hostEl.removeAttribute("data-gb-hijacked");
          if (wasHidden) scanWebConsent();
        }
      }, 360);
    }
  }
  function actOnWebConsentCard(card, kind) {
    if (!card) return;
    const targetBtn = kind === "once" ? card.buttons.onceEl || card.buttons.unspecifiedEl : kind === "persistent" ? card.buttons.persistentEl : card.buttons.denyEl;
    if (!targetBtn || !targetBtn.isConnected) {
      scanWebConsent();
      return;
    }
    const hostEl = card.hideEl || card.cardEl;
    state.handledCardEls.add(card.cardEl);
    if (hostEl) state.handledCardEls.add(hostEl);
    state.handledFingerprints.set(card.fingerprint, Date.now());
    state.detectedConsentCards = state.detectedConsentCards.filter(
      (c) => c.cardEl !== card.cardEl && (c.hideEl || c.cardEl) !== hostEl
    );
    safeClickHiddenCardButton(card, targetBtn);
    syncHijackedCards(state.detectedConsentCards);
    ctx.renderTop();
    ctx.renderBottom();
    if (kind === "once" || kind === "persistent") {
      setTimeout(() => ctx.refreshAll(false, true), 450);
      setTimeout(() => ctx.refreshAll(false, true), 1300);
    }
  }
  function scanWebConsent() {
    const cards = (
      /** @type {OverlayConsentCard[]} */
      scanGeminiConsentCards(document, topHost).filter(
        (c) => !bottomHost.contains(c.cardEl)
      )
    );
    const allowedConsentSources = [ctx.effectiveConnectorName()];
    const bridgeOrigin = state.dashboard?.service?.origin || "";
    const now = Date.now();
    const COOLDOWN_MS = 500;
    const remaining = [];
    const prevSig = state.detectedConsentCards.map((c) => c.fingerprint).join("|");
    const prevCount = state.detectedConsentCards.length;
    for (const card of cards) {
      if (!isBridgeConsentCard(card, allowedConsentSources, { bridgeOrigin })) continue;
      const hostEl = card.hideEl || card.cardEl;
      if (state.handledCardEls.has(card.cardEl) || hostEl && state.handledCardEls.has(hostEl)) continue;
      const lastHandledAt = state.handledFingerprints.get(card.fingerprint) ?? 0;
      const recentlyHandled = now - lastHandledAt < COOLDOWN_MS;
      if (state.skipWebConsent && !recentlyHandled) {
        const targetBtn = pickAutoWebConsentButton(card.buttons);
        if (targetBtn) {
          state.handledCardEls.add(card.cardEl);
          if (hostEl) state.handledCardEls.add(hostEl);
          state.handledFingerprints.set(card.fingerprint, now);
          safeClickHiddenCardButton(card, targetBtn);
          continue;
        }
      }
      remaining.push(card);
    }
    const nextSig = remaining.map((c) => c.fingerprint).join("|");
    state.detectedConsentCards = remaining;
    syncHijackedCards(remaining);
    if (remaining.length > prevCount) state.webCardMinimized = false;
    if (nextSig !== prevSig) {
      ctx.renderTop();
      ctx.renderBottom();
    }
  }
  let pathRevealToastEl = null;
  let pathRevealToastTimer = null;
  function canRevealPath() {
    const dash = state.dashboard;
    return Boolean(dash?.capabilities?.pathReveal) && typeof transport.revealPath === "function";
  }
  function clearPathRevealToast() {
    if (pathRevealToastTimer) clearTimeout(pathRevealToastTimer);
    pathRevealToastTimer = null;
    pathRevealToastEl?.remove?.();
    pathRevealToastEl = null;
  }
  function showPathRevealToast(anchorEl, message, tone = "info") {
    clearPathRevealToast();
    if (!message || !document.body) return;
    const toast = document.createElement("div");
    toast.className = "gb-path-reveal-toast";
    toast.setAttribute("data-gb-path-toast", "1");
    toast.setAttribute("data-tone", tone);
    toast.setAttribute("role", "status");
    toast.textContent = message;
    const rect = anchorEl?.getBoundingClientRect?.();
    if (rect && rect.width > 0 && rect.height > 0) {
      const vw = window.innerWidth || 1280;
      const left = Math.max(12, Math.min(vw - 352, rect.left));
      const top = rect.top > 48 ? rect.top - 38 : rect.bottom + 8;
      toast.style.left = `${Math.round(left)}px`;
      toast.style.top = `${Math.round(top)}px`;
    } else {
      toast.style.right = "16px";
      toast.style.bottom = "16px";
    }
    document.body.append(toast);
    pathRevealToastEl = toast;
    pathRevealToastTimer = setTimeout(() => clearPathRevealToast(), tone === "error" ? 3200 : 1800);
  }
  function clearRevealablePathButtons() {
    clearPathRevealToast();
    for (const btn of document.querySelectorAll('[data-gb-path-reveal="1"]')) {
      btn.remove();
    }
  }
  function setRevealButtonVisual(btn, visual) {
    btn.setAttribute("data-state", visual);
    const iconName = visual === "ok" ? "check" : visual === "error" ? "alert" : "folder";
    btn.replaceChildren(svgIcon(iconName, 12));
  }
  function createPathRevealButton(targetPath) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "gb-path-reveal-btn";
    btn.setAttribute("data-gb-path-reveal", "1");
    btn.setAttribute("data-gb-path", targetPath);
    btn.setAttribute("data-state", "idle");
    btn.setAttribute("title", tr4("overlay.revealPathTitle", { path: targetPath }));
    btn.setAttribute("aria-label", tr4("overlay.revealPathTitle", { path: targetPath }));
    btn.append(svgIcon("folder", 12));
    let resetTimer = null;
    btn.addEventListener("click", async (event) => {
      if (transport.mode === "extension" && event && event.isTrusted !== true) {
        return;
      }
      event?.preventDefault?.();
      event?.stopPropagation?.();
      if (btn.getAttribute("data-state") === "busy") return;
      if (!canRevealPath()) return;
      if (resetTimer) clearTimeout(resetTimer);
      btn.setAttribute("data-state", "busy");
      const currentPath = btn.getAttribute("data-gb-path") || targetPath;
      try {
        await transport.revealPath(currentPath, state.selectedProjectId || null);
        setRevealButtonVisual(btn, "ok");
        btn.setAttribute("title", tr4("overlay.revealPathDone", { path: currentPath }));
        resetTimer = setTimeout(() => {
          setRevealButtonVisual(btn, "idle");
          btn.setAttribute("title", tr4("overlay.revealPathTitle", { path: currentPath }));
        }, 1500);
      } catch (error) {
        const err = (
          /** @type {Error & { message?: string }} */
          error
        );
        const msg = err?.message || tr4("overlay.revealPathFailed");
        setRevealButtonVisual(btn, "error");
        btn.setAttribute("title", msg);
        showPathRevealToast(btn, msg, "error");
        resetTimer = setTimeout(() => {
          setRevealButtonVisual(btn, "idle");
          btn.setAttribute("title", tr4("overlay.revealPathTitle", { path: currentPath }));
        }, 2800);
      }
    });
    return btn;
  }
  const revealScanCache = /* @__PURE__ */ new WeakMap();
  function scanRevealablePaths() {
    if (!canRevealPath()) {
      clearRevealablePathButtons();
      return;
    }
    const projects = state.dashboard?.projects ?? [];
    const hasWorkspace = projects.length > 0;
    const projectsKey = projects.map((p) => `${p?.id || ""}:${p?.path || ""}`).join("|");
    const blockParentDirs = /* @__PURE__ */ new Map();
    const codes = document.querySelectorAll("code");
    for (const codeEl of codes) {
      if (!codeEl || !codeEl.parentElement) continue;
      if (topHost.contains(codeEl) || bottomHost.contains(codeEl)) continue;
      const existingNext = codeEl.nextSibling;
      const hasBtn = existingNext instanceof Element && existingNext.nodeType === 1 && existingNext.getAttribute?.("data-gb-path-reveal") === "1";
      const rawText = codeEl.textContent || "";
      const cached = revealScanCache.get(codeEl);
      if (cached && cached.projectsKey === projectsKey && cached.rawText === rawText && cached.hasBtn === hasBtn) {
        if (cached.insideExcluded) continue;
        const curParentDir = cached.blockEl ? blockParentDirs.get(cached.blockEl) || "" : "";
        if (cached.parentDir === curParentDir) {
          if (cached.blockEl && cached.nextDir) blockParentDirs.set(cached.blockEl, cached.nextDir);
          continue;
        }
      }
      const insideModelReply = isCodeInModelReply(codeEl);
      const insideExcluded = !insideModelReply || Boolean(
        codeEl.closest?.(
          'pre, a, button, textarea, input, [contenteditable="true"], [contenteditable=""], [data-gb-hijacked], remy-confirmation-card, remy-confirmation-card-v2, [data-preview-consent-card]'
        )
      );
      const blockEl = insideExcluded ? null : codeEl.closest?.("li, p, td, th, blockquote, h1, h2, h3, h4, h5, h6") || codeEl.parentElement;
      const parentDir = blockEl ? blockParentDirs.get(blockEl) || "" : "";
      const resolvedPath = insideExcluded ? null : extractRevealableLocalPath(rawText, { projects, hasWorkspace, parentDir });
      if (!resolvedPath) {
        if (hasBtn) existingNext.remove();
        revealScanCache.set(codeEl, {
          projectsKey,
          rawText,
          insideExcluded,
          blockEl,
          parentDir,
          nextDir: "",
          hasBtn: false
        });
        continue;
      }
      const nextDir = blockEl ? extractRevealParentDir(resolvedPath) || "" : "";
      if (blockEl && nextDir) {
        blockParentDirs.set(blockEl, nextDir);
      }
      if (hasBtn) {
        if (existingNext.getAttribute("data-gb-path") !== resolvedPath) {
          existingNext.setAttribute("data-gb-path", resolvedPath);
          existingNext.setAttribute("title", tr4("overlay.revealPathTitle", { path: resolvedPath }));
          existingNext.setAttribute("aria-label", tr4("overlay.revealPathTitle", { path: resolvedPath }));
        }
        revealScanCache.set(codeEl, {
          projectsKey,
          rawText,
          insideExcluded: false,
          blockEl,
          parentDir,
          nextDir,
          hasBtn: true
        });
        continue;
      }
      const btn = createPathRevealButton(resolvedPath);
      codeEl.parentElement.insertBefore(btn, codeEl.nextSibling);
      revealScanCache.set(codeEl, {
        projectsKey,
        rawText,
        insideExcluded: false,
        blockEl,
        parentDir,
        nextDir,
        hasBtn: true
      });
    }
  }
  function scanDomMcpActivity() {
    if (transport.mode !== "extension") return false;
    const generating = isGeminiGenerating(document);
    let calling = false;
    if (generating) {
      const responses = document.querySelectorAll("model-response");
      const lastResp = responses[responses.length - 1];
      if (lastResp) {
        const keywords = ["智枢", "axon"];
        for (const conn of state.dashboard?.connections ?? []) {
          const lbl = (conn?.label || "").trim().toLowerCase();
          if (lbl.length >= 3 && !keywords.includes(lbl)) keywords.push(lbl);
        }
        const spinners = lastResp.querySelectorAll(
          'remy-tool-call, [class*="tool-call"], [class*="extension-call"], mat-progress-spinner, mat-progress-bar, [role="progressbar"]'
        );
        for (const sp of spinners) {
          if (topHost.contains(sp) || bottomHost.contains(sp)) continue;
          const r = sp.getBoundingClientRect();
          if (!isVisibleRect(r, 8, 8)) continue;
          if (sp.tagName.toLowerCase().startsWith("remy-")) {
            calling = true;
            break;
          }
          let cur = sp;
          for (let d = 0; d < 4 && cur && cur !== lastResp; d++) {
            const txt = (cur.textContent || "").trim().toLowerCase();
            if (txt.length > 0 && txt.length <= 280 && keywords.some((k) => txt.includes(k))) {
              calling = true;
              break;
            }
            cur = cur.parentElement;
          }
          if (calling) break;
        }
      }
    }
    if (calling !== state.domMcpCalling) {
      state.domMcpCalling = calling;
      ctx.renderBottom();
    }
    return generating || calling;
  }
  return {
    syncHijackedCards,
    safeClickHiddenCardButton,
    actOnWebConsentCard,
    scanWebConsent,
    clearRevealablePathButtons,
    scanRevealablePaths,
    scanDomMcpActivity
  };
}

// src/overlay/drawer_views.js
import { LANG_OPTIONS, getLangPref, setLangPref, t as tr6 } from "./i18n.js";
import {
  describePolicySummary,
  el as el2,
  formatAction as formatAction3,
  formatInstallCommand,
  formatTime,
  isWindowsPlatform,
  sampleProjectPath
} from "./renderers.js";

// src/overlay/policy.js
import { t as tr5 } from "./i18n.js";
function sanitizeCommandPrefixes(list) {
  if (!Array.isArray(list)) return [];
  const seen = /* @__PURE__ */ new Set();
  const out = [];
  for (const item of list) {
    if (typeof item !== "string") continue;
    const cleaned = item.trim();
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
  }
  return out;
}
function supportsCommandPolicy(dash, rawPolicy = null) {
  return Boolean(
    dash?.capabilities?.command || rawPolicy && typeof rawPolicy === "object" && Object.prototype.hasOwnProperty.call(rawPolicy, "command")
  );
}
function defaultPolicy(connectionId, project, installedPlugins = [], withCommand = false) {
  const tasks = {};
  for (const t of project?.tasks ?? []) tasks[t] = "deny";
  const plugins = {};
  for (const pl of installedPlugins) {
    if (pl?.permissionKey) plugins[pl.permissionKey] = "deny";
  }
  const base = {
    connectionId,
    read: "deny",
    write: "deny",
    delete: "deny",
    push: "deny",
    power: "deny",
    tasks,
    plugins
  };
  if (withCommand) {
    base.command = "deny";
    base.commandAllowPrefixes = [];
  }
  return base;
}
function normalizePolicy(raw, connectionId, project, installedPlugins = [], withCommand = false) {
  const includeCommand = withCommand || Boolean(raw && Object.prototype.hasOwnProperty.call(raw, "command"));
  const base = defaultPolicy(connectionId, project, installedPlugins, includeCommand);
  if (!raw) return base;
  const pick = (v) => v === "allow" || v === "ask" || v === "deny" ? v : "deny";
  const allowed = new Set(project?.tasks ?? []);
  const tasks = { ...base.tasks };
  if (raw.tasks && typeof raw.tasks === "object") {
    for (const [k, v] of Object.entries(raw.tasks)) {
      if (allowed.has(k)) tasks[k] = pick(v);
    }
  }
  const allowedPlugins = new Set(installedPlugins.map((pl) => pl?.permissionKey).filter(Boolean));
  const plugins = { ...base.plugins };
  if (raw.plugins && typeof raw.plugins === "object") {
    for (const [k, v] of Object.entries(raw.plugins)) {
      if (allowedPlugins.has(k)) plugins[k] = pick(v);
    }
  }
  const normalized = {
    connectionId: raw.connectionId || connectionId,
    read: pick(raw.read),
    write: pick(raw.write),
    delete: pick(raw.delete),
    push: pick(raw.push),
    power: pick(raw.power),
    tasks,
    plugins
  };
  if (includeCommand) {
    normalized.command = pick(raw.command);
    normalized.commandAllowPrefixes = sanitizeCommandPrefixes(raw.commandAllowPrefixes);
  }
  return normalized;
}
function buildPresetPolicy(mode, connectionId, project, installedPlugins = [], withCommand = false) {
  const val = mode === "auto" ? "allow" : "ask";
  const tasks = {};
  for (const t of project?.tasks ?? []) tasks[t] = val;
  const plugins = {};
  for (const pl of installedPlugins) {
    if (pl?.permissionKey) plugins[pl.permissionKey] = val;
  }
  const policy = {
    connectionId,
    read: "allow",
    write: val,
    delete: val,
    push: val,
    power: val,
    tasks,
    plugins
  };
  if (withCommand) {
    policy.command = val;
    policy.commandAllowPrefixes = [];
  }
  return policy;
}
function createPolicyController(ctx) {
  const { state, transport } = ctx;
  function syncPolicySelection(forceReset = false) {
    const dash = state.dashboard;
    if (!dash) return;
    if (dash.connections.length === 0) {
      state.selectedConnectionId = dash.enforcement === "active" ? "" : "preview";
    } else if (!dash.connections.some((c) => c.id === state.selectedConnectionId)) {
      state.selectedConnectionId = dash.connections[0].id;
    }
    if (dash.projects.length === 0) {
      state.selectedProjectId = "";
      state.policyDraft = null;
      state.policyBaseline = null;
      state.policyRevision = 0;
      state.policyDirty = false;
      return;
    }
    if (!dash.projects.some((p) => p.id === state.selectedProjectId)) {
      const def = dash.projects.find((p) => p.isDefault) ?? dash.projects[0];
      state.selectedProjectId = def.id;
    }
    const project = dash.projects.find((p) => p.id === state.selectedProjectId);
    const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
    const matched = dash.policies.find(
      (entry) => entry.projectId === state.selectedProjectId && entry.policy?.connectionId === state.selectedConnectionId
    );
    const withCommand = supportsCommandPolicy(dash, matched?.policy);
    const serverPolicy = normalizePolicy(
      matched?.policy,
      state.selectedConnectionId,
      project,
      installedPlugins,
      withCommand
    );
    const serverRevision = matched?.revision ?? 0;
    if (forceReset || !state.policyDirty || !state.policyDraft) {
      state.policyBaseline = JSON.stringify(serverPolicy);
      state.policyDraft = JSON.parse(state.policyBaseline);
      state.policyRevision = serverRevision;
      state.policyDirty = false;
      if (state.policySaveState === "error") {
        state.policySaveState = "idle";
        state.policySaveMessage = "";
        state.policySaveCode = null;
      }
    }
  }
  function canEditPolicy(dash = state.dashboard) {
    return Boolean(dash?.capabilities?.policySave === true) && typeof transport.saveProjectPolicy === "function";
  }
  function canAddWorkspace(dash = state.dashboard) {
    return Boolean(dash?.capabilities?.workspaceAdd) && typeof transport.addWorkspace === "function";
  }
  function canRemoveWorkspace(dash = state.dashboard) {
    return Boolean(dash?.capabilities?.workspaceRemove) && typeof transport.removeWorkspace === "function";
  }
  function openWorkspaceAddForm() {
    const dash = state.dashboard;
    if (!canAddWorkspace(dash)) return;
    state.drawerTab = "settings";
    state.projectMenuOpen = false;
    state.riskConfirm = null;
    state.removingProjectConfirmId = null;
    state.workspaceAddForm = {
      path: "",
      name: "",
      makeDefault: (dash?.projects?.length ?? 0) === 0,
      submitting: false,
      error: ""
    };
    ctx.renderAll();
  }
  async function submitWorkspaceAdd() {
    const form = state.workspaceAddForm;
    if (!form || form.submitting) return;
    if (typeof transport.addWorkspace !== "function") {
      form.error = tr5("overlay.wsAddUnsupported");
      ctx.renderTop();
      return;
    }
    const rawPath = String(form.path ?? "").trim();
    const rawName = String(form.name ?? "").trim();
    const makeDefault = Boolean(form.makeDefault);
    if (!rawPath) {
      form.error = tr5("overlay.wsPathRequired");
      ctx.renderTop();
      return;
    }
    form.submitting = true;
    form.error = "";
    ctx.renderTop();
    try {
      const added = await transport.addWorkspace(rawPath, rawName, makeDefault);
      if (ctx.isDestroyed()) return;
      const nextId = typeof added?.id === "string" && added.id ? added.id : "";
      if (nextId) state.selectedProjectId = nextId;
      state.workspaceAddForm = null;
      state.projectMenuOpen = false;
      state.riskConfirm = null;
      await ctx.refreshAll(true, false);
      if (ctx.isDestroyed()) return;
      if (nextId && state.dashboard?.projects?.some((p) => p.id === nextId)) {
        state.selectedProjectId = nextId;
        syncPolicySelection(true);
        ctx.renderAll();
      }
      ctx.showToast(
        added?.isDefault ? tr5("overlay.wsReadyDefault", { name: nextId || rawPath }) : tr5("overlay.wsAddedSelected", { name: nextId || rawPath })
      );
    } catch (caught) {
      const err = (
        /** @type {Error & { message?: string, code?: string }} */
        caught
      );
      if (ctx.isDestroyed()) return;
      if (state.workspaceAddForm) {
        state.workspaceAddForm.submitting = false;
        state.workspaceAddForm.error = err?.message || tr5("overlay.wsAddFailed");
        ctx.renderTop();
      }
    }
  }
  async function confirmRemoveWorkspace(projectId) {
    const targetId = String(projectId ?? "").trim();
    if (!targetId || state.removingProjectId || !canRemoveWorkspace(state.dashboard)) return;
    state.removingProjectId = targetId;
    ctx.renderTop();
    try {
      const res = await transport.removeWorkspace(targetId);
      if (ctx.isDestroyed()) return;
      state.removingProjectConfirmId = null;
      state.removingProjectId = null;
      state.projectMenuOpen = false;
      state.riskConfirm = null;
      if (state.selectedProjectId === targetId) {
        const nextDefault = typeof res?.defaultProjectId === "string" && res.defaultProjectId ? res.defaultProjectId : "";
        state.selectedProjectId = nextDefault;
      }
      await ctx.refreshAll(true, false);
      if (ctx.isDestroyed()) return;
      const remaining = state.dashboard?.projects ?? [];
      if (!remaining.some((p) => p.id === state.selectedProjectId)) {
        state.selectedProjectId = remaining.find((p) => p.isDefault)?.id || remaining[0]?.id || "";
      }
      syncPolicySelection(true);
      ctx.renderAll();
      ctx.showToast(tr5("overlay.wsRemoved", { id: targetId }));
    } catch (caught) {
      const err = (
        /** @type {Error & { message?: string, code?: string }} */
        caught
      );
      if (ctx.isDestroyed()) return;
      state.removingProjectId = null;
      ctx.renderTop();
      ctx.showToast(err?.message || tr5("overlay.wsRemoveFailed"), "error");
    }
  }
  async function savePolicyObject(policyObj) {
    if (!policyObj || !state.selectedProjectId) return false;
    state.policySaveState = "saving";
    state.policySaveMessage = "";
    state.policySaveCode = null;
    ctx.renderAll();
    try {
      const saved = await transport.saveProjectPolicy(
        state.selectedProjectId,
        policyObj,
        state.policyRevision
      );
      state.policyRevision = saved?.revision ?? state.policyRevision + 1;
      state.policyBaseline = JSON.stringify(saved?.policy ?? policyObj);
      state.policyDraft = JSON.parse(state.policyBaseline);
      state.policyDirty = false;
      state.policySaveState = "saved";
      await ctx.refreshAll(true, true);
      state.policySaveState = "saved";
      return true;
    } catch (caught) {
      const error = (
        /** @type {Error & { message?: string, code?: string }} */
        caught
      );
      state.policySaveState = "error";
      state.policySaveCode = error?.code ?? null;
      state.policySaveMessage = error?.code === "revision_conflict" ? tr5("overlay.errPolicyConflict") : tr5("overlay.errSaveFailed", { msg: error?.message || tr5("overlay.errUnknown") });
      ctx.showToast(state.policySaveMessage, "error");
      return false;
    } finally {
      ctx.renderAll();
    }
  }
  async function applyApproveMode() {
    const dash = state.dashboard;
    if (!dash || !state.selectedProjectId) return;
    const project = dash.projects.find((p) => p.id === state.selectedProjectId);
    const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
    const withCommand = supportsCommandPolicy(dash, state.policyDraft);
    const nextPolicy = buildPresetPolicy("approve", state.selectedConnectionId, project, installedPlugins, withCommand);
    state.policyDraft = nextPolicy;
    state.policyDirty = JSON.stringify(nextPolicy) !== state.policyBaseline;
    if (dash.enforcement !== "active") {
      ctx.setSkipWebConsent(false);
      ctx.renderAll();
      return;
    }
    const ok = await savePolicyObject(nextPolicy);
    if (ok) {
      ctx.setSkipWebConsent(false);
      ctx.renderAll();
    }
  }
  async function executeRiskConfirm() {
    const req = state.riskConfirm;
    if (!req || !req.checked) return;
    state.riskConfirm = null;
    if (req.kind === "skip_web") {
      ctx.setSkipWebConsent(true);
      ctx.renderAll();
      return;
    }
    if (req.kind === "auto_all") {
      const dash = state.dashboard;
      if (!dash || !state.selectedProjectId) return;
      const project = dash.projects.find((p) => p.id === state.selectedProjectId);
      const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
      const withCommand = supportsCommandPolicy(dash, state.policyDraft);
      const nextPolicy = buildPresetPolicy("auto", state.selectedConnectionId, project, installedPlugins, withCommand);
      state.policyDraft = nextPolicy;
      state.policyDirty = JSON.stringify(nextPolicy) !== state.policyBaseline;
      if (dash.enforcement !== "active") {
        ctx.setSkipWebConsent(true);
        ctx.renderAll();
        return;
      }
      const ok = await savePolicyObject(nextPolicy);
      if (ok) {
        ctx.setSkipWebConsent(true);
        ctx.renderAll();
      }
    }
  }
  return {
    syncPolicySelection,
    canEditPolicy,
    canAddWorkspace,
    canRemoveWorkspace,
    openWorkspaceAddForm,
    submitWorkspaceAdd,
    confirmRemoveWorkspace,
    savePolicyObject,
    applyApproveMode,
    executeRiskConfirm
  };
}

// src/overlay/drawer_views.js
function createDrawerViewsController(ctx) {
  const { state, transport } = ctx;
  function renderUpdateBannerNode() {
    if (!ctx.hasPendingUpdateBanner()) return null;
    const info = state.updateInfo;
    const latestLabel = info.latestTag || `v${info.latestVersion}`;
    const curLabel = info.currentVersion ? tr6("overlay.updateCurrentVer", { ver: info.currentVersion }) : "";
    const dismissBtn = el2("button", {
      type: "button",
      class: "gb-btn-ghost",
      "data-action": "dismiss-update",
      text: tr6("overlay.updateDismiss")
    });
    dismissBtn.addEventListener("click", () => {
      ctx.saveDismissedUpdateVersion(info.latestVersion);
      ctx.renderBottom();
      ctx.renderTop();
    });
    return el2("div", { class: "gb-update-banner", "data-section": "repo-update-banner" }, [
      el2("div", { class: "gb-update-banner-head" }, [
        el2("h4", { class: "gb-update-banner-title", text: tr6("overlay.updateFound", { tag: latestLabel }) }),
        curLabel ? el2("span", { class: "gb-update-banner-ver", text: curLabel }) : null
      ]),
      info.summary ? el2("p", { class: "gb-update-banner-sub", text: info.summary }) : null,
      el2("div", { class: "gb-update-banner-actions" }, [
        info.releaseUrl ? el2("a", {
          class: "gb-update-link-btn",
          "data-action": "open-release",
          href: info.releaseUrl,
          target: "_blank",
          rel: "noopener noreferrer",
          text: tr6("overlay.updateGoGithub")
        }) : null,
        dismissBtn
      ])
    ]);
  }
  function renderVersionFooterNode() {
    const info = state.updateInfo;
    const curVer = info?.currentVersion || ctx.localExtensionVersion();
    const verLabel = curVer ? `v${curVer}` : tr6("overlay.verLocal");
    let statusText = "";
    if (state.updateChecking) {
      statusText = tr6("overlay.verChecking");
    } else if (info?.hasUpdate && info.latestVersion) {
      statusText = tr6("overlay.verNewAvailable", { tag: info.latestTag || `v${info.latestVersion}` });
    } else if (info?.ok === true) {
      statusText = tr6("overlay.verUpToDate");
    } else if (info?.ok === false) {
      statusText = tr6("overlay.verFailed");
    }
    const actions = [];
    if (typeof transport.checkUpdate === "function") {
      const checkBtn = el2("button", {
        type: "button",
        class: "gb-version-link",
        "data-action": "check-repo-update",
        disabled: state.updateChecking,
        text: state.updateChecking ? tr6("overlay.verChecking") : tr6("overlay.verCheckBtn")
      });
      checkBtn.addEventListener("click", () => {
        ctx.checkForRepoUpdate({ force: true, quiet: false });
      });
      actions.push(checkBtn);
    }
    return el2("div", { class: "gb-version-foot", "data-section": "repo-version-footer" }, [
      el2("span", {
        class: "gb-version-meta",
        text: statusText ? `智枢 ${verLabel} · ${statusText}` : `智枢 ${verLabel}`
      }),
      actions.length > 0 ? el2("span", { class: "gb-version-actions" }, actions) : null
    ]);
  }
  function renderTri(value, disabled, onPick) {
    const grp = el2("div", { class: "gb-tri", role: "radiogroup" });
    for (const o of TRI_OPTIONS) {
      const b = el2("button", {
        type: "button",
        class: "gb-tri-btn",
        role: "radio",
        "aria-checked": String(value === o.value),
        "data-v": o.value,
        disabled,
        text: tr6(o.labelKey)
      });
      b.addEventListener("click", () => {
        if (!disabled && value !== o.value) onPick(o.value);
      });
      grp.append(b);
    }
    return grp;
  }
  function buildSkipWebPolicyBlocks() {
    const tipBlock = el2("div", { class: "gb-risk-tip" }, [
      el2("strong", { text: tr6("overlay.officialAuthTitle") }),
      el2("p", {
        text: tr6("overlay.officialAuthBody")
      })
    ]);
    const policyLink = (item) => el2("a", {
      href: item.href,
      target: "_blank",
      rel: "noopener noreferrer",
      text: tr6(item.labelKey)
    });
    const warnBlock = el2("div", { class: "gb-risk-warning" }, [
      el2("strong", { text: tr6("overlay.platformRiskTitle") }),
      el2("p", {}, [
        tr6("overlay.platformRiskBefore"),
        policyLink(POLICY_LINKS[0]),
        tr6("overlay.platformRiskOr"),
        policyLink(POLICY_LINKS[1]),
        tr6("overlay.platformRiskAfter")
      ])
    ]);
    return [tipBlock, warnBlock];
  }
  function renderRiskConfirmBox() {
    const req = state.riskConfirm;
    const isLocalAll = req.kind === "auto_all";
    const box = el2("div", { class: "gb-risk-confirm", role: "alertdialog", "aria-label": tr6("overlay.riskConfirmAria") });
    box.append(
      el2("div", { class: "gb-risk-head" }, [
        el2("span", { class: "gb-icon-badge", "data-tone": "danger" }, [svgIcon("alert", 14)]),
        el2("h4", {
          class: "gb-risk-title",
          text: isLocalAll ? tr6("overlay.riskTitleAutoAll") : tr6("overlay.riskTitleSkipWeb")
        })
      ]),
      el2("p", {
        class: "gb-risk-msg",
        text: isLocalAll ? tr6("overlay.riskPromptLocal") : tr6("overlay.riskPromptCloud")
      }),
      ...buildSkipWebPolicyBlocks()
    );
    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.checked = Boolean(req.checked);
    const checkLabel = el2(
      "label",
      { class: "gb-risk-check", "data-checked": String(Boolean(req.checked)) },
      [checkbox, el2("span", { text: tr6("overlay.riskCheckText") })]
    );
    const cancelBtn = el2("button", { type: "button", class: "gb-btn-ghost", text: tr6("overlay.cancel") });
    cancelBtn.addEventListener("click", () => {
      state.riskConfirm = null;
      ctx.renderTop();
    });
    const confirmBtn = el2("button", {
      type: "button",
      class: "gb-btn-danger-solid",
      disabled: !req.checked,
      text: tr6("overlay.confirm")
    });
    confirmBtn.addEventListener("click", (event) => {
      if (!ctx.isTrustedClick(event)) return;
      ctx.executeRiskConfirm();
    });
    checkbox.addEventListener("change", () => {
      req.checked = checkbox.checked;
      checkLabel.setAttribute("data-checked", String(req.checked));
      confirmBtn.disabled = !req.checked;
    });
    box.append(checkLabel, el2("div", { class: "gb-risk-foot" }, [cancelBtn, confirmBtn]));
    return box;
  }
  function renderWorkspaceAddBox() {
    const formState = state.workspaceAddForm;
    const win = isWindowsPlatform();
    const form = el2("form", {
      class: "gb-ws-box",
      role: "dialog",
      "aria-label": tr6("overlay.wsAddTitle"),
      novalidate: "novalidate"
    });
    form.append(
      el2("div", { class: "gb-ws-head" }, [
        el2("div", { class: "gb-ws-head-main" }, [
          el2("span", { class: "gb-icon-badge", "data-tone": "cobalt" }, [svgIcon("folder", 14)]),
          el2("h4", { class: "gb-ws-title", text: tr6("overlay.wsAddTitle") })
        ])
      ]),
      el2("p", {
        class: "gb-ws-hint",
        text: tr6("overlay.wsAddDesc")
      })
    );
    const pathInput = document.createElement("input");
    pathInput.type = "text";
    pathInput.className = "gb-ws-input";
    pathInput.name = "workspace-path";
    pathInput.setAttribute("data-field", "workspace-path");
    pathInput.setAttribute("autocomplete", "off");
    pathInput.setAttribute("spellcheck", "false");
    pathInput.placeholder = sampleProjectPath(win);
    pathInput.value = formState.path || "";
    pathInput.disabled = Boolean(formState.submitting);
    const nameInput = document.createElement("input");
    nameInput.type = "text";
    nameInput.className = "gb-ws-input";
    nameInput.name = "workspace-name";
    nameInput.setAttribute("data-field", "workspace-name");
    nameInput.setAttribute("autocomplete", "off");
    nameInput.setAttribute("spellcheck", "false");
    nameInput.placeholder = tr6("overlay.wsNamePlaceholder");
    nameInput.value = formState.name || "";
    nameInput.disabled = Boolean(formState.submitting);
    const defCheckbox = document.createElement("input");
    defCheckbox.type = "checkbox";
    defCheckbox.setAttribute("data-field", "workspace-default");
    defCheckbox.checked = Boolean(formState.makeDefault);
    defCheckbox.disabled = Boolean(formState.submitting);
    const defLabel = el2(
      "label",
      { class: "gb-ws-check", "data-checked": String(Boolean(formState.makeDefault)) },
      [defCheckbox, el2("span", { text: tr6("overlay.wsSetDefault") })]
    );
    const cancelBtn = el2("button", {
      type: "button",
      class: "gb-btn-ghost",
      disabled: Boolean(formState.submitting),
      text: tr6("overlay.cancel")
    });
    cancelBtn.addEventListener("click", () => {
      if (state.workspaceAddForm?.submitting) return;
      state.workspaceAddForm = null;
      ctx.renderAll();
    });
    const submitBtn = el2("button", {
      type: "submit",
      class: "gb-btn-primary",
      "data-action": "submit-workspace-add",
      disabled: Boolean(formState.submitting) || !String(formState.path || "").trim(),
      text: formState.submitting ? tr6("overlay.wsAdding") : tr6("overlay.wsAddTitle")
    });
    const handleFieldKeyDown = (ev) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        if (!state.workspaceAddForm?.submitting) {
          state.workspaceAddForm = null;
          ctx.renderAll();
        }
      } else if (ev.key === "Enter" && !ev.isComposing) {
        ev.stopPropagation();
      }
    };
    pathInput.addEventListener("input", () => {
      formState.path = pathInput.value;
      submitBtn.disabled = Boolean(formState.submitting) || !String(formState.path || "").trim();
    });
    pathInput.addEventListener("keydown", handleFieldKeyDown);
    nameInput.addEventListener("input", () => {
      formState.name = nameInput.value;
    });
    nameInput.addEventListener("keydown", handleFieldKeyDown);
    defCheckbox.addEventListener("change", () => {
      formState.makeDefault = defCheckbox.checked;
      defLabel.setAttribute("data-checked", String(formState.makeDefault));
    });
    form.addEventListener("submit", (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      ctx.submitWorkspaceAdd();
    });
    form.append(
      el2("label", { class: "gb-ws-field" }, [
        el2("span", { class: "gb-ws-label", text: tr6("overlay.wsPathLabel") }),
        pathInput
      ]),
      el2("label", { class: "gb-ws-field" }, [
        el2("span", { class: "gb-ws-label", text: tr6("overlay.wsNameLabel") }),
        nameInput
      ]),
      defLabel
    );
    if (formState.error) {
      form.append(el2("div", { class: "gb-ws-error", role: "alert", text: formState.error }));
    }
    form.append(el2("div", { class: "gb-ws-foot" }, [cancelBtn, submitBtn]));
    return form;
  }
  function renderSetupGuideContent() {
    const dash = state.dashboard;
    const svcReady = !state.transportError && dash?.service?.state === "ready";
    const needsPair = svcReady && dash?.enforcement === "active" && (dash?.connections?.length ?? 0) === 0;
    const isOfflineOnly = !state.transportError && !svcReady;
    const isChromium = transport.browserKind === "chromium";
    const extId = transport.extensionId || "";
    const win = isWindowsPlatform();
    const step1Cmd = formatInstallCommand({ isWindows: win, extId: isChromium ? extId : "" });
    const sampleProj = sampleProjectPath(win);
    let steps;
    let introText;
    let statusHint;
    if (needsPair) {
      const origin = dash?.service?.origin || "";
      const hasPublicOrigin = /^https:\/\//i.test(origin);
      introText = hasPublicOrigin ? tr6("overlay.setupReadyDesc") : tr6("overlay.setupLocalOnlyDesc");
      statusHint = hasPublicOrigin ? tr6("overlay.setupReadyStatus") : tr6("overlay.setupLocalOnlyStatus");
      steps = hasPublicOrigin ? [
        {
          num: "1",
          title: tr6("overlay.setupStepCopyMcp"),
          cmd: `${origin.replace(/\/$/, "")}/mcp`
        },
        {
          num: "2",
          title: tr6("overlay.setupStepPairCode"),
          cmd: tr6("overlay.setupCmdApprove")
        }
      ] : [
        {
          num: "1",
          title: tr6("overlay.setupStepTunnelA"),
          cmd: tr6("overlay.setupCmdServeOrigin")
        },
        {
          num: "2",
          title: tr6("overlay.setupStepReverseProxyB"),
          cmd: tr6("overlay.setupCmdServeOrigin")
        },
        {
          num: "3",
          title: tr6("overlay.setupStepPairCode"),
          cmd: tr6("overlay.setupCmdApprove")
        }
      ];
    } else if (isOfflineOnly) {
      introText = tr6("overlay.setupOfflineDesc");
      statusHint = tr6("overlay.setupOfflineStatus");
      steps = [
        { num: "1", title: tr6("overlay.setupOfflineStep1"), cmd: tr6("overlay.setupCmdServeOrigin") },
        { num: "2", title: tr6("overlay.setupOfflineStep2"), cmd: tr6("overlay.setupCmdApprove") }
      ];
    } else {
      introText = tr6("overlay.setupNotInstalledDesc");
      statusHint = state.transportError || tr6("overlay.setupNotInstalledStatus");
      steps = [
        { num: "1", title: tr6("overlay.setupNotInstalledStep1"), cmd: step1Cmd },
        { num: "2", title: tr6("overlay.setupNotInstalledStep2"), cmd: sampleProj },
        { num: "3", title: tr6("overlay.setupNotInstalledStep3"), cmd: tr6("overlay.setupCmdApprove") }
      ];
    }
    const wrap = el2("div", { class: "gb-setup" }, [
      el2("p", {
        class: "gb-setup-intro",
        text: introText
      })
    ]);
    const list = el2("div", { class: "gb-setup-list" });
    for (const s of steps) {
      const copyBtn = el2("button", { type: "button", class: "gb-copy-btn", text: tr6("overlay.copy") });
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(s.cmd);
          copyBtn.textContent = tr6("overlay.copied");
          setTimeout(() => {
            copyBtn.textContent = tr6("overlay.copy");
          }, 1600);
        } catch {
          ctx.showToast(tr6("overlay.copyManual"), "error");
        }
      });
      list.append(
        el2("div", { class: "gb-setup-step" }, [
          el2("div", { class: "gb-setup-head" }, [
            el2("span", { class: "gb-setup-num", text: s.num }),
            el2("span", { class: "gb-setup-title", text: s.title })
          ]),
          el2("div", { class: "gb-setup-cmd-row" }, [
            el2("code", { class: "gb-setup-cmd", text: s.cmd }),
            copyBtn
          ])
        ])
      );
    }
    wrap.append(list);
    const retryBtn = el2("button", {
      type: "button",
      class: "gb-btn-primary",
      disabled: state.loading,
      text: state.loading ? tr6("overlay.checking") : tr6("overlay.recheckConn")
    });
    retryBtn.addEventListener("click", () => ctx.refreshAll(true, false));
    wrap.append(
      el2("div", { class: "gb-setup-foot" }, [
        el2("span", {
          style: "font-size:11.5px;color:var(--ink-muted);",
          text: statusHint
        }),
        retryBtn
      ])
    );
    return wrap;
  }
  function renderDrawer() {
    if (!state.drawerTab) {
      state.lastAnimatedDrawerTab = null;
      return null;
    }
    const animateDrawer = state.drawerTab !== state.lastAnimatedDrawerTab;
    state.lastAnimatedDrawerTab = state.drawerTab;
    const svcReady = !state.transportError && state.dashboard?.service?.state === "ready";
    const needsPair = svcReady && state.dashboard?.enforcement === "active" && (state.dashboard?.connections?.length ?? 0) === 0;
    if (state.drawerTab === "setup" && svcReady && !needsPair) {
      state.drawerTab = "settings";
    }
    const isSetup = state.drawerTab === "setup";
    const isSettings = state.drawerTab === "settings";
    const isNotes = state.drawerTab === "notes";
    const drawerTitle = isSetup ? needsPair ? tr6("overlay.drawerSetupPair") : tr6("overlay.drawerSetupConnect") : isSettings ? tr6("overlay.drawerSettings") : isNotes ? tr6("overlay.drawerNotes") : tr6("overlay.drawerRecords");
    const drawer = el2("section", {
      class: "gb-drawer",
      role: "dialog",
      "aria-label": drawerTitle,
      "data-animate": animateDrawer ? "true" : null
    });
    const dash = state.dashboard;
    const titleWrap = el2("div", { class: "gb-drawer-title" }, [
      svgIcon(isSetup ? "terminal" : isSettings ? "sliders" : isNotes ? "message" : "clock", 14),
      el2("span", { text: drawerTitle })
    ]);
    const allowWorkspaceAdd = ctx.canAddWorkspace(dash);
    const allowWorkspaceRemove = ctx.canRemoveWorkspace(dash);
    const hasInteractiveProjectMenu = Boolean(
      isSettings && dash && dash.service?.state === "ready" && (dash.projects.length > 1 || dash.projects.length === 1 && (allowWorkspaceAdd || allowWorkspaceRemove))
    );
    if (hasInteractiveProjectMenu) {
      const chev = svgIcon("chevRight", 11, "gb-chev");
      chev.setAttribute("data-open", String(state.projectMenuOpen));
      const trigger = el2(
        "button",
        {
          type: "button",
          class: "gb-proj-trigger",
          "aria-haspopup": "listbox",
          "aria-expanded": String(state.projectMenuOpen),
          "aria-label": allowWorkspaceAdd ? tr6("overlay.switchWorkspaceAria") : tr6("overlay.switchProjectAria")
        },
        [el2("span", { text: state.selectedProjectId || dash.projects[0]?.id || "" }), chev]
      );
      trigger.addEventListener("click", () => {
        state.projectMenuOpen = !state.projectMenuOpen;
        if (!state.projectMenuOpen) state.removingProjectConfirmId = null;
        ctx.renderTop();
      });
      const wrap = el2("div", { class: "gb-select-wrap" }, [trigger]);
      if (state.projectMenuOpen) {
        const menu = el2("div", { class: "gb-proj-menu", role: "listbox", "aria-label": tr6("overlay.selectWorkspaceAria") });
        for (const p of dash.projects) {
          const selected = p.id === state.selectedProjectId;
          const confirmingThis = allowWorkspaceRemove && state.removingProjectConfirmId === p.id;
          const busyRemovingThis = state.removingProjectId === p.id;
          if (confirmingThis) {
            const confirmBtn = el2("button", {
              type: "button",
              class: "gb-proj-confirm-ok",
              "data-action": "confirm-workspace-remove",
              "data-project-id": p.id,
              disabled: busyRemovingThis,
              title: tr6("overlay.removeWsConfirmTitle"),
              text: busyRemovingThis ? tr6("overlay.removing") : tr6("overlay.confirmRemove")
            });
            confirmBtn.addEventListener("click", (ev) => {
              ev.stopPropagation();
              ctx.confirmRemoveWorkspace(p.id);
            });
            const cancelBtn = el2("button", {
              type: "button",
              class: "gb-proj-confirm-cancel",
              "data-action": "cancel-workspace-remove",
              disabled: busyRemovingThis,
              text: tr6("overlay.cancel")
            });
            cancelBtn.addEventListener("click", (ev) => {
              ev.stopPropagation();
              state.removingProjectConfirmId = null;
              ctx.renderTop();
            });
            menu.append(
              el2("div", { class: "gb-proj-confirm-row", role: "group", "aria-label": tr6("overlay.removeWsAria", { id: p.id }) }, [
                el2("span", {
                  class: "gb-proj-confirm-text",
                  title: tr6("overlay.removeWsPromptTitle", { id: p.id }),
                  text: tr6("overlay.removeWsPrompt", { id: p.id })
                }),
                el2("div", { class: "gb-proj-confirm-acts" }, [confirmBtn, cancelBtn])
              ])
            );
            continue;
          }
          const item = el2(
            "button",
            {
              type: "button",
              class: "gb-proj-item",
              role: "option",
              "aria-selected": String(selected),
              title: p.path || p.id
            },
            [
              el2("span", { class: "gb-proj-item-main" }, [
                el2("span", { class: "gb-proj-item-name", text: p.id }),
                p.isDefault ? el2("span", { class: "gb-proj-default", text: tr6("overlay.defaultBadge") }) : null
              ]),
              selected ? el2("span", { class: "gb-chip-dot" }) : null
            ]
          );
          item.addEventListener("click", () => {
            state.selectedProjectId = p.id;
            state.projectMenuOpen = false;
            state.riskConfirm = null;
            state.workspaceAddForm = null;
            state.removingProjectConfirmId = null;
            ctx.syncPolicySelection(true);
            ctx.renderAll();
          });
          if (!allowWorkspaceRemove) {
            menu.append(item);
          } else {
            const delBtn = el2(
              "button",
              {
                type: "button",
                class: "gb-proj-del-btn",
                "data-action": "request-workspace-remove",
                "data-project-id": p.id,
                disabled: Boolean(state.removingProjectId),
                title: tr6("overlay.removeWsBtnTitle", { id: p.id }),
                "aria-label": tr6("overlay.removeWsBtnAria", { id: p.id })
              },
              [svgIcon("trash", 12)]
            );
            delBtn.addEventListener("click", (ev) => {
              ev.stopPropagation();
              state.removingProjectConfirmId = p.id;
              ctx.renderTop();
            });
            menu.append(el2("div", { class: "gb-proj-row" }, [item, delBtn]));
          }
        }
        if (allowWorkspaceAdd) {
          menu.append(el2("div", { class: "gb-proj-sep", role: "separator" }));
          const addItem = el2(
            "button",
            {
              type: "button",
              class: "gb-proj-item gb-proj-add",
              "data-action": "open-workspace-add"
            },
            [el2("span", { text: tr6("overlay.addWorkspaceBtn") })]
          );
          addItem.addEventListener("click", () => ctx.openWorkspaceAddForm());
          menu.append(addItem);
        }
        wrap.append(menu);
      }
      titleWrap.append(wrap);
    } else if (isSettings && dash && dash.service?.state === "ready" && dash.projects.length === 0 && allowWorkspaceAdd && !state.workspaceAddForm) {
      const addTrigger = el2(
        "button",
        {
          type: "button",
          class: "gb-proj-trigger",
          "data-accent": "cobalt",
          "data-action": "open-workspace-add",
          "aria-label": tr6("overlay.wsAddTitle")
        },
        [el2("span", { text: tr6("overlay.addWorkspaceBtn") })]
      );
      addTrigger.addEventListener("click", () => ctx.openWorkspaceAddForm());
      titleWrap.append(addTrigger);
    } else if (isSettings && state.selectedProjectId) {
      titleWrap.append(el2("span", { class: "gb-chip", text: state.selectedProjectId }));
    }
    const headActions = [];
    if (isSettings && svcReady && !needsPair) {
      const recordsSwitchBtn = el2(
        "button",
        {
          type: "button",
          class: "gb-mini-btn",
          "data-action": "open-records-drawer",
          title: tr6("overlay.viewRecords"),
          "aria-label": tr6("overlay.viewRecords")
        },
        [svgIcon("clock", 14)]
      );
      recordsSwitchBtn.addEventListener("click", () => ctx.openOrToggleDrawer("records"));
      headActions.push(recordsSwitchBtn);
    }
    const closeBtn = el2("button", { type: "button", class: "gb-mini-btn", title: tr6("overlay.closeEsc"), "aria-label": tr6("overlay.close") }, [
      svgIcon("close", 14)
    ]);
    closeBtn.addEventListener("click", () => {
      ctx.closeDrawerWithSmoothIsland();
    });
    headActions.push(closeBtn);
    drawer.append(
      el2("div", { class: "gb-drawer-head" }, [
        titleWrap,
        headActions.length > 1 ? el2("div", { style: "display:inline-flex;align-items:center;gap:4px;" }, headActions) : closeBtn
      ])
    );
    const body = el2("div", { class: "gb-drawer-body" });
    if (isSetup || state.transportError) {
      body.append(renderSetupGuideContent());
    } else if (!dash) {
      body.append(el2("div", { class: "gb-empty", text: tr6("overlay.loading") }));
    } else if (isSettings) {
      const updateBanner = renderUpdateBannerNode();
      if (updateBanner) body.append(updateBanner);
      const notInstalled = dash.enforcement !== "active";
      if (dash.service?.state !== "ready") {
        body.append(renderSetupGuideContent());
      } else if (state.workspaceAddForm) {
        body.append(renderWorkspaceAddBox());
      } else if (dash.projects.length === 0) {
        if (allowWorkspaceAdd) {
          const addBtn = el2(
            "button",
            {
              type: "button",
              class: "gb-btn-primary",
              "data-action": "open-workspace-add"
            },
            [el2("span", { text: tr6("overlay.addWorkspaceBtn") })]
          );
          addBtn.addEventListener("click", () => ctx.openWorkspaceAddForm());
          body.append(
            el2("div", { class: "gb-empty-box" }, [
              el2("div", { class: "gb-empty-title", text: tr6("overlay.noWsTitle") }),
              el2("p", {
                class: "gb-empty-sub",
                text: tr6("overlay.noWsDesc")
              }),
              addBtn
            ])
          );
        } else {
          body.append(el2("div", { class: "gb-empty", text: tr6("overlay.noProjectHint", { path: sampleProjectPath() }) }));
        }
      } else if (!notInstalled && dash.connections.length === 0) {
        body.append(renderSetupGuideContent());
      } else if (state.riskConfirm) {
        body.append(renderRiskConfirmBox());
      } else {
        const project = dash.projects.find((p) => p.id === state.selectedProjectId) ?? dash.projects[0];
        const installedPlugins = Array.isArray(dash.plugins) ? dash.plugins : [];
        const draft = state.policyDraft;
        const policyEditable = ctx.canEditPolicy(dash);
        const saving = state.policySaveState === "saving" || !policyEditable;
        const effectivePolicy = state.policyBaseline || draft;
        const summary = describePolicySummary(effectivePolicy, project, installedPlugins);
        const simpleMode = summary.mode;
        if (dash?.capabilities?.sessionModes && typeof transport.setSessionMode === "function") {
          const curSess = ctx.currentChatSession(dash);
          const curMode = curSess?.mode || "inherit";
          const canSwitch = Boolean(curSess) && !state.sessionModeSaving;
          const seg = el2("div", { class: "gb-session-seg", role: "group", "aria-label": tr6("overlay.sessionPermTitle") });
          for (const opt of SESSION_MODE_OPTIONS) {
            const btn = el2("button", {
              type: "button",
              class: "gb-session-seg-btn",
              "data-action": "session-mode",
              "data-mode": opt.value,
              "aria-pressed": String(curMode === opt.value),
              disabled: !canSwitch,
              text: tr6(opt.labelKey)
            });
            btn.addEventListener("click", () => {
              if (opt.value !== curMode) ctx.submitSessionMode(opt.value);
            });
            seg.append(btn);
          }
          body.append(
            el2("div", { class: "gb-session-box", "data-section": "session-mode" }, [
              el2("div", { class: "gb-session-head" }, [
                el2("h4", { class: "gb-session-title", text: tr6("overlay.sessionPermTitle") }),
                curSess && curMode !== "inherit" ? el2("span", {
                  class: "gb-chip",
                  "data-tone": curMode === "disabled" ? "danger" : "cobalt",
                  text: SESSION_MODE_BADGE_KEYS[curMode] ? tr6(SESSION_MODE_BADGE_KEYS[curMode]) : curMode
                }) : null
              ]),
              seg,
              el2("p", {
                class: "gb-session-hint",
                text: curSess ? tr6("overlay.sessionPermDescActive") : tr6("overlay.sessionPermDescNoTicket")
              })
            ])
          );
        }
        if (!policyEditable) {
          const summaryText = summary.detail ? tr6("overlay.activePolicyWithDetail", { label: summary.label, detail: summary.detail }) : tr6("overlay.activePolicy", { label: summary.label });
          body.append(
            el2("div", {
              class: "gb-custom-summary",
              "data-elevated": String(Boolean(summary.elevated)),
              text: summaryText
            }),
            el2("div", {
              class: "gb-custom-summary",
              "data-elevated": "false",
              text: tr6("overlay.readOnlyPolicyNotice")
            })
          );
        } else {
          const approveCard = el2(
            "button",
            {
              type: "button",
              class: "gb-mode-card",
              role: "radio",
              "aria-checked": String(simpleMode === "approve"),
              disabled: saving
            },
            [
              el2("span", { class: "gb-mode-head" }, [
                el2("span", { class: "gb-mode-title" }, [
                  el2("span", { class: "gb-icon-badge", "data-tone": simpleMode === "approve" ? "cobalt" : "neutral" }, [
                    svgIcon("shield", 13)
                  ]),
                  tr6("overlay.modeApproveTitle")
                ]),
                simpleMode === "approve" ? el2("span", { class: "gb-chip", "data-tone": "cobalt", text: tr6("overlay.enabledBadge") }) : null
              ]),
              el2("span", {
                class: "gb-mode-desc",
                text: tr6("overlay.modeApproveDesc")
              })
            ]
          );
          approveCard.addEventListener("click", () => ctx.applyApproveMode());
          const autoCard = el2(
            "button",
            {
              type: "button",
              class: "gb-mode-card",
              role: "radio",
              "aria-checked": String(simpleMode === "auto"),
              "data-auto": "true",
              disabled: saving
            },
            [
              el2("span", { class: "gb-mode-head" }, [
                el2("span", { class: "gb-mode-title" }, [
                  el2("span", { class: "gb-icon-badge", "data-tone": simpleMode === "auto" ? "auto" : "neutral" }, [
                    svgIcon("bolt", 13)
                  ]),
                  tr6("overlay.modeAutoTitle")
                ]),
                simpleMode === "auto" ? el2("span", { class: "gb-chip", "data-tone": "auto", text: tr6("overlay.enabledBadge") }) : null
              ]),
              el2("span", {
                class: "gb-mode-desc",
                text: tr6("overlay.modeAutoDesc")
              })
            ]
          );
          autoCard.addEventListener("click", () => {
            if (simpleMode === "auto" && state.skipWebConsent) return;
            state.riskConfirm = { kind: "auto_all", checked: false };
            ctx.renderTop();
          });
          body.append(
            el2("div", { class: "gb-mode-grid", role: "radiogroup", "aria-label": tr6("overlay.permModeAria") }, [
              approveCard,
              autoCard
            ])
          );
          if (simpleMode === "custom") {
            const summaryText = summary.detail ? tr6("overlay.activePolicyWithDetail", { label: summary.label, detail: summary.detail }) : tr6("overlay.activePolicy", { label: summary.label });
            body.append(
              el2("div", {
                class: "gb-custom-summary",
                "data-elevated": String(Boolean(summary.elevated)),
                text: state.policyDirty ? `${summaryText}${tr6("overlay.unsavedSuffix")}` : summaryText
              })
            );
          }
        }
        const skipToggle = el2("button", {
          type: "button",
          class: "gb-toggle-pill",
          role: "switch",
          "aria-checked": String(state.skipWebConsent),
          "aria-label": tr6("overlay.skipWebLabel")
        });
        skipToggle.addEventListener("click", (event) => {
          if (!ctx.isTrustedClick(event)) return;
          if (state.skipWebConsent) {
            ctx.setSkipWebConsent(false);
            ctx.renderAll();
          } else {
            state.riskConfirm = { kind: "skip_web", checked: false };
            ctx.renderTop();
          }
        });
        body.append(
          el2("div", { class: "gb-switch-row", "data-on": String(state.skipWebConsent) }, [
            el2("div", { class: "gb-switch-left" }, [
              el2("span", { class: "gb-icon-badge", "data-tone": state.skipWebConsent ? "cobalt" : "neutral" }, [
                svgIcon("cloud", 13)
              ]),
              el2("div", { class: "gb-switch-info" }, [
                el2("div", { class: "gb-switch-title", text: tr6("overlay.skipWebLabel") })
              ])
            ]),
            skipToggle
          ])
        );
        if (state.policySaveState === "error") {
          const errRow = el2(
            "div",
            { style: "display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;" },
            [el2("span", { style: "font-size:12px;color:var(--danger);", text: state.policySaveMessage })]
          );
          if (state.policySaveCode === "revision_conflict") {
            const reloadBtn = el2("button", { type: "button", class: "gb-btn-ghost", text: tr6("overlay.reloadConfig") });
            reloadBtn.addEventListener("click", () => ctx.refreshAll(true, false));
            errRow.append(reloadBtn);
          }
          body.append(errRow);
        }
        const moreChev = svgIcon("chevRight", 12, "gb-chev");
        moreChev.setAttribute("data-open", String(state.moreSettingsOpen));
        const moreBtn = el2(
          "button",
          {
            type: "button",
            class: "gb-more-toggle",
            "aria-expanded": String(state.moreSettingsOpen)
          },
          [
            moreChev,
            el2("span", { text: state.moreSettingsOpen ? tr6("overlay.hideMoreSettings") : tr6("overlay.moreSettings") })
          ]
        );
        moreBtn.addEventListener("click", () => {
          state.moreSettingsOpen = !state.moreSettingsOpen;
          ctx.renderTop();
        });
        body.append(moreBtn);
        if (state.moreSettingsOpen) {
          const adv = el2("div", { class: "gb-advanced-wrap" });
          if (dash.connections.length > 1) {
            const connSel = el2("select", { class: "gb-select", "aria-label": tr6("overlay.connIdentityAria") });
            for (const c of dash.connections) {
              const opt = el2("option", { value: c.id, text: c.label || c.id });
              if (c.id === state.selectedConnectionId) opt.selected = true;
              connSel.append(opt);
            }
            connSel.addEventListener("change", () => {
              state.selectedConnectionId = connSel.value;
              ctx.syncPolicySelection(true);
              ctx.renderAll();
            });
            adv.append(el2("div", {}, [el2("span", { class: "gb-select-wrap" }, [connSel])]));
          }
          const setField = (k, v) => {
            draft[k] = v;
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const setTask = (taskName, v) => {
            draft.tasks = { ...draft.tasks ?? {}, [taskName]: v };
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const setPlugin = (permKey, v) => {
            draft.plugins = { ...draft.plugins ?? {}, [permKey]: v };
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const makeRow = (name, sub, value, onPick, warn = false) => el2("div", { class: "gb-prow" }, [
            el2("div", { class: "gb-prow-info" }, [
              el2("div", { class: "gb-prow-name", text: name }),
              sub ? el2("div", { class: warn ? "gb-prow-sub warn" : "gb-prow-sub", text: sub }) : null
            ]),
            renderTri(value, saving, onPick)
          ]);
          const hasCommandCap = supportsCommandPolicy(dash, draft);
          const removeCmdPrefix = (prefix) => {
            draft.commandAllowPrefixes = sanitizeCommandPrefixes(
              (draft.commandAllowPrefixes ?? []).filter((p) => p !== prefix)
            );
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const leftRows = [
            el2("h4", { class: "gb-box-title", text: tr6("overlay.finePermTitle", { path: project.path }) }),
            makeRow(tr6("overlay.permRead"), tr6("overlay.permReadDesc"), draft.read, (v) => setField("read", v)),
            makeRow(tr6("overlay.permWrite"), tr6("overlay.permWriteDesc"), draft.write, (v) => setField("write", v))
          ];
          if (hasCommandCap) {
            leftRows.push(
              makeRow(
                tr6("overlay.permCmd"),
                tr6("overlay.permCmdDesc"),
                draft.command ?? "deny",
                (v) => setField("command", v),
                draft.command === "allow"
              )
            );
            const prefixes = sanitizeCommandPrefixes(draft.commandAllowPrefixes);
            if (prefixes.length > 0 && draft.command === "ask") {
              leftRows.push(
                el2("div", { class: "gb-prefix-bar", "aria-label": tr6("overlay.allowedPrefixesAria") }, [
                  el2("span", { class: "gb-prefix-label", text: tr6("overlay.allowedPrefixesLabel") }),
                  ...prefixes.map((prefix) => {
                    if (!policyEditable) {
                      return el2("span", { class: "gb-prefix-chip" }, [el2("span", { text: prefix })]);
                    }
                    const delBtn = el2("button", {
                      type: "button",
                      class: "gb-prefix-del",
                      disabled: saving,
                      title: tr6("overlay.revokePrefixTitle", { prefix }),
                      "aria-label": tr6("overlay.revokePrefixTitle", { prefix }),
                      text: "×"
                    });
                    delBtn.addEventListener("click", () => removeCmdPrefix(prefix));
                    return el2("span", { class: "gb-prefix-chip" }, [el2("span", { text: prefix }), delBtn]);
                  })
                ])
              );
            }
          }
          for (const t of project.tasks) {
            leftRows.push(makeRow(tr6("overlay.taskRow", { name: t }), "", draft.tasks?.[t] ?? "deny", (v) => setTask(t, v)));
          }
          const leftBox = el2("div", { class: "gb-box" }, leftRows);
          const rightBox = el2("div", { class: "gb-box gb-box-danger" }, [
            el2("h4", { class: "gb-box-title", text: tr6("overlay.highRiskTitle") }),
            makeRow(tr6("overlay.permDelete"), tr6("overlay.permDeleteDesc"), draft.delete, (v) => setField("delete", v)),
            makeRow(tr6("overlay.permPush"), tr6("overlay.permPushDesc"), draft.push, (v) => setField("push", v)),
            makeRow(tr6("overlay.permPower"), tr6("overlay.permPowerDesc"), draft.power, (v) => setField("power", v), true)
          ]);
          adv.append(el2("div", { class: "gb-perm-cols" }, [leftBox, rightBox]));
          if (installedPlugins.length > 0) {
            const pluginBox = el2("div", { class: "gb-box" }, [
              el2("h4", { class: "gb-box-title", text: tr6("overlay.pluginsTitle", { count: installedPlugins.length }) }),
              ...installedPlugins.map(
                (pl) => makeRow(
                  pl.name || pl.id,
                  pl.description || tr6("overlay.pluginFallbackDesc", { key: pl.permissionKey }),
                  draft.plugins?.[pl.permissionKey] ?? "deny",
                  (v) => setPlugin(pl.permissionKey, v),
                  pl.risk === "high"
                )
              )
            ]);
            adv.append(pluginBox);
          }
          if (policyEditable) {
            const footActions = el2("div", { class: "gb-apr-actions" });
            if (state.policyDirty && !saving) {
              const resetBtn = el2("button", { type: "button", class: "gb-btn-ghost", text: tr6("overlay.reset") });
              resetBtn.addEventListener("click", () => {
                state.policyDraft = JSON.parse(state.policyBaseline);
                state.policyDirty = false;
                ctx.renderTop();
              });
              footActions.append(resetBtn);
            }
            const saveBtn = el2("button", {
              type: "button",
              class: "gb-btn-primary",
              disabled: notInstalled || saving || !state.policyDirty,
              text: notInstalled ? tr6("overlay.backendNotConnected") : saving ? tr6("overlay.saving") : tr6("overlay.saveFineSettings")
            });
            saveBtn.addEventListener("click", () => ctx.savePolicyObject(state.policyDraft));
            footActions.append(saveBtn);
            adv.append(
              el2("div", { class: "gb-perm-foot" }, [
                el2("span", {
                  style: "font-size:11.5px;color:var(--ink-muted);",
                  text: notInstalled ? tr6("overlay.previewNotEnforced") : state.policyDirty ? tr6("overlay.unsavedChanges") : tr6("overlay.policyVersion", { rev: state.policyRevision })
                }),
                footActions
              ])
            );
          }
          const connInput = el2("input", {
            type: "text",
            class: "gb-ws-input",
            value: state.connectorNameDraft,
            placeholder: tr6("overlay.connNamePlaceholder", { name: ctx.defaultConnectorName }),
            "aria-label": tr6("overlay.connNameAria"),
            "data-field": "connector-name"
          });
          connInput.addEventListener("input", () => {
            state.connectorNameDraft = connInput.value;
          });
          const saveConnectorName = () => {
            const next = normalizeConnectorName(connInput.value);
            ctx.setConnectorName(next);
            ctx.showToast(tr6("overlay.connNameSaved", { name: ctx.effectiveConnectorName() }), "ok");
            ctx.renderAll();
          };
          connInput.addEventListener("keydown", (ev) => {
            if (ev.key === "Enter") {
              ev.preventDefault();
              saveConnectorName();
            }
          });
          const connSaveBtn = el2("button", {
            type: "button",
            class: "gb-btn-ghost",
            "data-action": "save-connector-name",
            text: tr6("overlay.save")
          });
          connSaveBtn.addEventListener("click", saveConnectorName);
          const connectorBox = el2("div", { class: "gb-box", "data-section": "connector-name" }, [
            el2("h4", { class: "gb-box-title", text: tr6("overlay.connNameBoxTitle") }),
            el2("div", { class: "gb-connector-inline-form" }, [connInput, connSaveBtn]),
            el2("div", {
              style: "font-size:11.5px;color:var(--ink-muted);margin-top:6px;line-height:1.45;",
              text: tr6("overlay.connNameBoxHint", { name: ctx.defaultConnectorName })
            })
          ]);
          adv.append(connectorBox);
          const langSel = el2("select", {
            class: "gb-select",
            "aria-label": tr6("lang.toggleAria"),
            "data-field": "ui-language"
          });
          const curLangPref = getLangPref();
          for (const opt of LANG_OPTIONS) {
            const label = opt.value === "auto" ? tr6("lang.auto") : opt.label;
            const o = el2("option", { value: opt.value, text: label });
            if (opt.value === curLangPref) o.selected = true;
            langSel.append(o);
          }
          langSel.addEventListener("change", () => {
            const next = langSel.value;
            setLangPref(next);
            if (dash?.capabilities?.uiLanguage === true && typeof transport.setLanguage === "function") {
              transport.setLanguage(next).catch(() => {
              });
            }
            const optObj = LANG_OPTIONS.find((x) => x.value === next);
            const label = !optObj || optObj.value === "auto" ? tr6("lang.auto") : optObj.label;
            ctx.showToast(tr6("lang.saved", { current: label }), "ok");
            ctx.renderAll();
          });
          const langBox = el2("div", { class: "gb-box", "data-section": "ui-language" }, [
            el2("h4", { class: "gb-box-title", text: tr6("overlay.langBoxTitle") }),
            langSel,
            el2("div", {
              style: "font-size:11.5px;color:var(--ink-muted);margin-top:6px;line-height:1.45;",
              text: tr6("overlay.langBoxHint")
            })
          ]);
          adv.append(langBox);
          body.append(adv);
        }
      }
      body.append(renderVersionFooterNode());
    } else if (isNotes) {
      body.append(ctx.renderNotesDrawerBody(dash));
    } else {
      if (state.activities.length === 0) {
        body.append(el2("div", { class: "gb-empty", text: tr6("overlay.recordsEmpty") }));
      } else {
        for (const a of state.activities) {
          const rawMeta = STATUS_META[a.status];
          const meta = rawMeta ? { label: tr6(rawMeta.labelKey), tone: rawMeta.tone } : { label: a.status, tone: "neutral" };
          const row = el2("div", { class: "gb-list-row" }, [
            el2("div", { class: "gb-list-head" }, [
              el2("strong", { text: formatAction3(a.action, a.actionLabel) }),
              el2("span", { class: "gb-chip", "data-tone": meta.tone, text: meta.label })
            ]),
            el2("div", {
              style: "font-size:11.5px;color:var(--ink-muted);margin-bottom:3px;",
              text: `${a.projectId || ""} · ${formatTime(a.createdAt)}`.replace(/^ · /, "")
            }),
            el2("div", { style: "font-size:12.5px;color:var(--ink-sec);", text: a.summary || "" })
          ]);
          if (a.log) {
            const det = el2("details", { class: "gb-log-details", open: state.expandedLogIds.has(a.id) }, [
              el2("summary", { text: tr6("overlay.recordsViewLog") }),
              el2("pre", { class: "gb-log-pre", text: a.log })
            ]);
            det.addEventListener("toggle", () => {
              if (det.open) state.expandedLogIds.add(a.id);
              else state.expandedLogIds.delete(a.id);
            });
            row.append(det);
          }
          body.append(row);
        }
        if (state.activityNextCursor) {
          const moreBtn = el2("button", {
            type: "button",
            class: "gb-btn-ghost",
            disabled: state.loadingMoreActivity,
            text: state.loadingMoreActivity ? tr6("overlay.recordsLoadingMore") : tr6("overlay.recordsLoadMore")
          });
          moreBtn.addEventListener("click", async () => {
            state.loadingMoreActivity = true;
            ctx.renderTop();
            try {
              if (typeof transport.listActivity !== "function") return;
              const res = await transport.listActivity(state.activityNextCursor);
              const seen = new Set(state.activities.map((x) => x.id));
              for (const x of res.items ?? []) {
                if (!seen.has(x.id)) state.activities.push(x);
              }
              state.activityNextCursor = res.nextCursor ?? null;
            } catch (err) {
              ctx.showToast(err?.message || tr6("overlay.recordsLoadFailed"), "error");
            } finally {
              state.loadingMoreActivity = false;
              ctx.renderTop();
            }
          });
          body.append(el2("div", { style: "text-align:center;margin-top:4px;" }, [moreBtn]));
        }
      }
    }
    drawer.append(body);
    return drawer;
  }
  return {
    renderUpdateBannerNode,
    renderVersionFooterNode,
    renderTri,
    buildSkipWebPolicyBlocks,
    renderRiskConfirmBox,
    renderWorkspaceAddBox,
    renderSetupGuideContent,
    renderDrawer
  };
}

// src/overlay/interject_queue.js
import { t as tr7 } from "./i18n.js";
import { el as el3, formatAction as formatAction4, formatTime as formatTime2 } from "./renderers.js";
function createInterjectQueue(ctx) {
  const { state, transport, topRoot, bottomRoot, bottomHost, particleLayer } = ctx;
  let activateMorphTimer = null;
  let noteDecrementTimer = null;
  let dotAbsorbTimer = null;
  function triggerActivateMorph() {
    if (prefersReducedMotion()) return;
    state.activateMorph = { startedAt: performance.now(), durationMs: ACTIVATE_MORPH_MS };
    if (activateMorphTimer) clearTimeout(activateMorphTimer);
    activateMorphTimer = setTimeout(() => {
      state.activateMorph = null;
      activateMorphTimer = null;
      if (!ctx.isDestroyed()) ctx.renderBottom(true);
    }, ACTIVATE_MORPH_MS + 40);
  }
  function triggerDotAbsorbFlash() {
    if (ctx.isDestroyed() || prefersReducedMotion()) return;
    state.dotAbsorbUntil = performance.now() + 620;
    if (dotAbsorbTimer) clearTimeout(dotAbsorbTimer);
    dotAbsorbTimer = setTimeout(() => {
      state.dotAbsorbUntil = 0;
      dotAbsorbTimer = null;
      if (!ctx.isDestroyed()) ctx.renderBottom(true);
    }, 640);
    ctx.renderBottom(true);
  }
  function launchNoteParticlesToDot(tone = "cobalt") {
    if (ctx.isDestroyed() || prefersReducedMotion()) return;
    const notesBtn = bottomRoot.querySelector('[data-action="open-notes"]');
    const dotEl = bottomRoot.querySelector(".gb-dot");
    if (!notesBtn || !dotEl) return;
    const hostRect = bottomHost.getBoundingClientRect?.();
    const srcRect = notesBtn.getBoundingClientRect?.();
    const dstRect = dotEl.getBoundingClientRect?.();
    if (!hostRect || !srcRect || !dstRect || hostRect.width <= 0 || srcRect.width <= 0 || dstRect.width <= 0) {
      return;
    }
    const sx = srcRect.left + srcRect.width / 2 - hostRect.left;
    const sy = srcRect.top + srcRect.height / 2 - hostRect.top;
    const tx = dstRect.left + dstRect.width / 2 - hostRect.left;
    const ty = dstRect.top + dstRect.height / 2 - hostRect.top;
    const dist = Math.hypot(tx - sx, ty - sy);
    if (!Number.isFinite(dist) || dist < 12) return;
    const count = 7;
    let maxEndMs = 0;
    for (let i = 0; i < count; i++) {
      const size = 2.6 + i % 3 * 0.7;
      const angle = i / count * Math.PI * 2 - 0.6;
      const burstR = 8 + i % 3 * 4.5;
      const bx = sx + Math.cos(angle) * burstR;
      const by = sy + Math.sin(angle) * burstR;
      const arcLift = (i % 2 === 0 ? -1 : 1) * (10 + i % 3 * 5);
      const mx = (sx + tx) * 0.5 + (i - 3) * 6;
      const my = (sy + ty) * 0.5 + arcLift;
      const delay = i * 42;
      const dur = 860 + i % 3 * 85;
      if (delay + dur > maxEndMs) maxEndMs = delay + dur;
      const p = el3("span", {
        class: "gb-note-particle",
        "data-tone": tone === "warn" ? "warn" : "cobalt"
      });
      p.style.width = `${size}px`;
      p.style.height = `${size}px`;
      p.style.setProperty("--sx", `${(sx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--sy", `${(sy - size / 2).toFixed(1)}px`);
      p.style.setProperty("--bx", `${(bx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--by", `${(by - size / 2).toFixed(1)}px`);
      p.style.setProperty("--mx", `${(mx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--my", `${(my - size / 2).toFixed(1)}px`);
      p.style.setProperty("--tx", `${(tx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--ty", `${(ty - size / 2).toFixed(1)}px`);
      p.style.setProperty("--delay", `${delay}ms`);
      p.style.setProperty("--dur", `${dur}ms`);
      particleLayer.append(p);
      setTimeout(() => p.remove(), delay + dur + 80);
    }
    setTimeout(() => triggerDotAbsorbFlash(), Math.max(420, maxEndMs - 140));
  }
  function syncNoteCountDisplay(actualCount, hasSteer) {
    if (hasSteer) state.noteCountTone = "warn";
    else if (actualCount > 0) state.noteCountTone = "cobalt";
    if (state.noteCountDisplay === null || prefersReducedMotion()) {
      if (noteDecrementTimer) clearTimeout(noteDecrementTimer);
      noteDecrementTimer = null;
      state.noteCountDisplay = actualCount;
      return state.noteCountDisplay;
    }
    if (actualCount >= state.noteCountDisplay) {
      if (noteDecrementTimer) clearTimeout(noteDecrementTimer);
      noteDecrementTimer = null;
      state.noteCountDisplay = actualCount;
      return state.noteCountDisplay;
    }
    if (!noteDecrementTimer) {
      const stepDown = () => {
        noteDecrementTimer = null;
        if (ctx.isDestroyed()) return;
        const latestQueued = (Array.isArray(state.dashboard?.ownerNotes) ? state.dashboard.ownerNotes : []).filter(
          (n) => n.status === "queued"
        );
        const target = latestQueued.length;
        if (state.noteCountDisplay === null || state.noteCountDisplay <= target) {
          state.noteCountDisplay = target;
          return;
        }
        const nextVal = state.noteCountDisplay - 1;
        state.noteCountDisplay = nextVal;
        state.noteCountTickAt = performance.now();
        const hitZero = nextVal === 0 && target === 0;
        const particleTone = state.noteCountTone;
        if (hitZero) {
          launchNoteParticlesToDot(particleTone);
        }
        ctx.renderBottom(true);
        if (nextVal > target) {
          noteDecrementTimer = setTimeout(stepDown, 260);
        }
      };
      noteDecrementTimer = setTimeout(stepDown, 220);
    }
    return state.noteCountDisplay;
  }
  async function submitEnqueueNote() {
    const text = (state.noteDraft ?? "").trim();
    if (!text || state.noteSubmitting || typeof transport.enqueueNote !== "function") return;
    state.noteSubmitting = true;
    ctx.renderTop();
    try {
      const curPath = location.pathname || "/";
      const curSess = ctx.currentChatSession(state.dashboard);
      const useSessionScope = Boolean(!isHomeUrlPath(curPath) && curSess && state.noteScope !== "global");
      const targetCid = useSessionScope ? curSess.cid || state.selectedConnectionId || state.dashboard?.connections?.[0]?.id || "*" : state.noteCid || "*";
      const opts = useSessionScope ? { sessionPath: curPath, scope: "session" } : { scope: "global" };
      await transport.enqueueNote(text, state.noteMode, targetCid, opts);
      state.noteDraft = "";
      ctx.showToast(
        state.noteMode === "steer" ? tr7("overlay.toastSteerSent") : useSessionScope ? tr7("overlay.toastNoteSessionQueued") : tr7("overlay.toastNoteGlobalQueued"),
        "ok"
      );
      await ctx.refreshAll(false, true);
    } catch (caught) {
      const error = (
        /** @type {Error & { message?: string }} */
        caught
      );
      ctx.showToast(error?.message || tr7("overlay.errSendNoteFailed"), "error");
    } finally {
      state.noteSubmitting = false;
      ctx.renderAll();
    }
  }
  async function submitCancelNote(noteId) {
    if (!noteId || state.cancellingNoteIds.has(noteId) || typeof transport.cancelNote !== "function") return;
    state.cancellingNoteIds.add(noteId);
    ctx.renderTop();
    try {
      const res = await transport.cancelNote(noteId);
      ctx.showToast(res?.note ? tr7("overlay.toastNoteCancelled") : tr7("overlay.toastNoteAlreadyDone"));
      await ctx.refreshAll(false, true);
    } catch (caught) {
      const error = (
        /** @type {Error & { message?: string }} */
        caught
      );
      ctx.showToast(error?.message || tr7("overlay.errCancelNoteFailed"), "error");
    } finally {
      state.cancellingNoteIds.delete(noteId);
      ctx.renderAll();
    }
  }
  function renderNotesDrawerBody(dash) {
    const notes = Array.isArray(dash.ownerNotes) ? dash.ownerNotes : [];
    const connections = Array.isArray(dash.connections) ? dash.connections : [];
    const mode = state.noteMode === "steer" ? "steer" : "note";
    const submitting = state.noteSubmitting;
    const wrap = el3("div", { class: "gb-notes-wrap" });
    const modeNoteBtn = el3("button", {
      type: "button",
      class: "gb-notes-seg-btn",
      "data-mode": "note",
      "aria-pressed": String(mode === "note"),
      disabled: submitting,
      text: tr7("overlay.noteModeNote")
    });
    const modeSteerBtn = el3("button", {
      type: "button",
      class: "gb-notes-seg-btn",
      "data-mode": "steer",
      "aria-pressed": String(mode === "steer"),
      disabled: submitting,
      text: tr7("overlay.noteModeSteer")
    });
    modeNoteBtn.addEventListener("click", () => {
      state.noteMode = "note";
      ctx.renderTop();
    });
    modeSteerBtn.addEventListener("click", () => {
      state.noteMode = "steer";
      ctx.renderTop();
    });
    const curPath = location.pathname || "/";
    const curSess = ctx.currentChatSession(dash);
    const canScopeSession = Boolean(!isHomeUrlPath(curPath) && curSess);
    const effectiveScope = canScopeSession && state.noteScope !== "global" ? "session" : "global";
    const scopeSeg = canScopeSession ? (() => {
      const sessBtn = el3("button", {
        type: "button",
        class: "gb-notes-seg-btn",
        "data-scope": "session",
        "aria-pressed": String(effectiveScope === "session"),
        disabled: submitting,
        text: tr7("overlay.noteScopeSession")
      });
      const globalBtn = el3("button", {
        type: "button",
        class: "gb-notes-seg-btn",
        "data-scope": "global",
        "aria-pressed": String(effectiveScope === "global"),
        disabled: submitting,
        text: tr7("overlay.noteScopeGlobal")
      });
      sessBtn.addEventListener("click", () => {
        state.noteScope = "session";
        ctx.renderTop();
      });
      globalBtn.addEventListener("click", () => {
        state.noteScope = "global";
        ctx.renderTop();
      });
      return el3("div", { class: "gb-notes-seg", role: "group", "aria-label": tr7("overlay.noteScopeAria") }, [sessBtn, globalBtn]);
    })() : null;
    const visibleNotes = notes.filter((n) => {
      if (n.scope === "session" && n.sessionPath && !isHomeUrlPath(curPath)) {
        return n.sessionPath === curPath;
      }
      return true;
    });
    const queuedCount = visibleNotes.filter((n) => n.status === "queued").length;
    wrap.append(
      el3("div", { class: "gb-notes-bar" }, [
        el3("div", { class: "gb-notes-seg", role: "group", "aria-label": tr7("overlay.noteTypeAria") }, [modeNoteBtn, modeSteerBtn]),
        scopeSeg,
        queuedCount > 0 ? el3("span", { class: "gb-chip", "data-tone": "cobalt", text: tr7("overlay.noteQueuedCount", { count: queuedCount }) }) : null
      ]),
      el3("p", {
        class: "gb-notes-hint",
        "data-mode": mode,
        text: mode === "steer" ? tr7("overlay.noteSteerHint") : tr7("overlay.noteNormalHint")
      })
    );
    if (connections.length > 1) {
      const sel = (
        /** @type {HTMLSelectElement} */
        el3("select", {
          class: "gb-notes-select",
          "aria-label": tr7("overlay.noteTargetConnAria"),
          disabled: submitting
        })
      );
      sel.append(el3("option", { value: "*", text: tr7("overlay.noteAllConns") }));
      for (const c of connections) {
        sel.append(el3("option", { value: c.id, text: c.label || c.id }));
      }
      sel.value = connections.some((c) => c.id === state.noteCid) ? state.noteCid : "*";
      sel.addEventListener("change", () => {
        state.noteCid = sel.value || "*";
      });
      wrap.append(sel);
    }
    const sendBtn = (
      /** @type {HTMLButtonElement} */
      el3("button", {
        type: "button",
        class: mode === "steer" ? "gb-btn-danger" : "gb-btn-primary",
        "data-action": "gb-note-send",
        disabled: submitting || !state.noteDraft.trim(),
        text: submitting ? tr7("overlay.noteSending") : mode === "steer" ? tr7("overlay.noteSendSteer") : tr7("overlay.noteSendNote")
      })
    );
    const textarea = (
      /** @type {HTMLTextAreaElement} */
      el3("textarea", {
        class: "gb-notes-textarea",
        rows: "2",
        "data-gb-note-input": "1",
        disabled: submitting,
        placeholder: mode === "steer" ? tr7("overlay.noteSteerPlaceholder") : tr7("overlay.noteNormalPlaceholder"),
        "aria-label": tr7("overlay.noteInputAria")
      })
    );
    textarea.value = state.noteDraft;
    textarea.addEventListener("input", () => {
      state.noteDraft = textarea.value;
      sendBtn.disabled = submitting || !textarea.value.trim();
    });
    textarea.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
        ev.preventDefault();
        if (!submitting && textarea.value.trim()) submitEnqueueNote();
      }
    });
    sendBtn.addEventListener("click", () => submitEnqueueNote());
    wrap.append(
      el3("div", { class: "gb-notes-composer" }, [
        textarea,
        el3("div", { class: "gb-notes-actions" }, [sendBtn])
      ])
    );
    if (visibleNotes.length === 0) {
      wrap.append(el3("div", { class: "gb-empty", text: tr7("overlay.noteEmpty") }));
    } else {
      const list = el3("div", { class: "gb-notes-list", "aria-label": tr7("overlay.noteListAria") });
      const connMap = new Map(connections.map((c) => [c.id, c.label || c.id]));
      for (const note of visibleNotes.slice(0, 10)) {
        const stRaw = (
          /** @type {Record<string, { labelKey: string, tone: string }>} */
          OWNER_NOTE_STATUS_META[note.status]
        );
        const stMeta = stRaw ? { label: tr7(stRaw.labelKey), tone: stRaw.tone } : { label: note.status, tone: "neutral" };
        const isSteer = note.mode === "steer";
        const sender = String(note.from ?? "").trim();
        const isAgentSender = Boolean(sender && sender.toLowerCase() !== "owner");
        const cancelling = state.cancellingNoteIds.has(note.id);
        const tagChildren = [
          el3("span", {
            class: "gb-chip",
            "data-tone": isSteer ? "danger" : "neutral",
            text: isSteer ? tr7("overlay.noteTagSteer") : tr7("overlay.noteTagNote")
          }),
          el3("span", { class: "gb-chip", "data-tone": stMeta.tone, text: stMeta.label })
        ];
        if (note.scope === "global") {
          tagChildren.push(el3("span", { class: "gb-chip", "data-tone": "neutral", text: tr7("overlay.noteTagBroadcast") }));
        } else if (note.scope === "session") {
          tagChildren.push(el3("span", { class: "gb-chip", "data-tone": "neutral", text: tr7("overlay.noteScopeSession") }));
        }
        if (isAgentSender) {
          tagChildren.push(
            el3("span", {
              class: "gb-chip",
              "data-tone": "cobalt",
              "data-sender": sender,
              text: tr7("overlay.noteFrom", { sender })
            })
          );
        }
        const row = el3(
          "div",
          {
            class: "gb-note-row",
            "data-note-id": note.id,
            "data-status": note.status,
            "data-mode": note.mode,
            "data-from": sender || "owner"
          },
          [
            el3("div", { class: "gb-note-head" }, [
              el3("div", { class: "gb-note-tags" }, tagChildren),
              el3("span", { class: "gb-note-time", text: formatTime2(note.createdAt) })
            ]),
            el3("p", { class: "gb-note-text", text: note.text })
          ]
        );
        const metaParts = [];
        if (note.deliveredTool) metaParts.push(tr7("overlay.noteDelivered", { tool: formatAction4(note.deliveredTool) }));
        if (note.cid && note.cid !== "*") metaParts.push(tr7("overlay.noteConn", { conn: connMap.get(note.cid) || note.cid }));
        if (metaParts.length > 0 || note.status === "queued") {
          const foot = el3("div", { class: "gb-note-foot" }, [
            el3("span", { class: "gb-note-meta", text: metaParts.join(" · ") })
          ]);
          if (note.status === "queued" && typeof transport.cancelNote === "function") {
            const cancelBtn = el3("button", {
              type: "button",
              class: "gb-btn-ghost",
              "data-action": "gb-note-cancel",
              "data-note-id": note.id,
              disabled: cancelling,
              text: cancelling ? tr7("overlay.noteCancelling") : tr7("overlay.noteCancel")
            });
            cancelBtn.addEventListener("click", () => submitCancelNote(note.id));
            foot.append(cancelBtn);
          }
          row.append(foot);
        }
        list.append(row);
      }
      wrap.append(list);
    }
    return wrap;
  }
  function isTypingInNoteInput() {
    const root = (
      /** @type {ShadowRoot | Document | null} */
      topRoot.getRootNode?.()
    );
    const activeEl = root?.activeElement;
    return activeEl?.getAttribute?.("data-gb-note-input") === "1";
  }
  function cleanupTimers() {
    if (activateMorphTimer) {
      clearTimeout(activateMorphTimer);
      activateMorphTimer = null;
    }
    if (noteDecrementTimer) {
      clearTimeout(noteDecrementTimer);
      noteDecrementTimer = null;
    }
    if (dotAbsorbTimer) {
      clearTimeout(dotAbsorbTimer);
      dotAbsorbTimer = null;
    }
  }
  return {
    triggerActivateMorph,
    triggerDotAbsorbFlash,
    launchNoteParticlesToDot,
    syncNoteCountDisplay,
    submitEnqueueNote,
    submitCancelNote,
    renderNotesDrawerBody,
    isTypingInNoteInput,
    cleanupTimers
  };
}

// src/overlay/island_bar.js
import { t as tr8 } from "./i18n.js";
import { describePolicySummary as describePolicySummary2, el as el4, isHighRiskItem as isHighRiskItem2 } from "./renderers.js";

// src/overlay/island_anchor.js
function createIslandAnchorController(ctx, hooks) {
  const { state, transport, topHost, bottomHost, topRoot, bottomRoot } = ctx;
  let observedPill = null;
  let paddedContainer = null;
  let paddedOrigBottom = "";
  let topPadContainer = null;
  let topPadOrig = "";
  let topPadBasePx = 0;
  let cachedScroller = null;
  let lastChatClearance = 0;
  let lastIsHomeMode = isHomePage(document, null);
  let lastPathname = location.pathname || "/";
  let lastStableRect = null;
  const shuttleState = {
    active: false,
    targetIsHome: lastIsHomeMode,
    rafId: 0,
    cx: 0,
    y: 0,
    w: 0,
    startY: 0,
    vcx: 0,
    vy: 0,
    vwVel: 0,
    dirY: 1,
    minSafeW: 220,
    passedTarget: false,
    compactSwitched: false,
    lastTs: 0,
    elapsedMs: 0,
    holdFrames: 0
  };
  let hasInitialAnchor = false;
  let handoffChecked = false;
  let bottomBaseStyled = false;
  let lastSavedHandoffSig = "";
  let trackRaf = 0;
  let trackUntil = 0;
  let routeWatchTimer = null;
  let cachedFound = null;
  let cachedModes = null;
  let cachedHeadingEl = null;
  let cachedBaseZ = 992;
  let lastDomScanAt = 0;
  let lastModesScanAt = 0;
  let lastMetaScanAt = 0;
  let lastSilentSig = "";
  const pillResizeObserver = typeof ResizeObserver === "function" ? new ResizeObserver(() => {
    syncAnchors(false);
  }) : null;
  const topResizeObserver = typeof ResizeObserver === "function" ? new ResizeObserver(() => {
    syncChatBottomClearance();
  }) : null;
  topResizeObserver?.observe(topHost);
  function restorePaddedContainer() {
    if (!paddedContainer) return;
    paddedContainer.style.paddingBottom = paddedOrigBottom;
    paddedContainer.removeAttribute("data-gb-padded");
    paddedContainer = null;
    paddedOrigBottom = "";
  }
  function restoreChatClearance() {
    if (topPadContainer) {
      topPadContainer.style.paddingTop = topPadOrig;
      topPadContainer = null;
      topPadOrig = "";
      topPadBasePx = 0;
    }
    if (cachedScroller) {
      cachedScroller.removeAttribute("data-gb-chat-scroller");
      cachedScroller.style.removeProperty("--gb-chat-clearance");
    }
    lastChatClearance = 0;
  }
  function syncChatBottomClearance() {
    if (cachedFound?.explicit || lastIsHomeMode || !cachedFound?.pill?.isConnected) {
      if (lastChatClearance !== 0 || topPadContainer) restoreChatClearance();
      return;
    }
    const topRect = topHost.getBoundingClientRect();
    const topH = Math.ceil(topRect.height);
    const desired = topH > 4 ? topH + 22 : 0;
    if (!cachedScroller || !cachedScroller.isConnected) {
      cachedScroller = findChatScroller(document);
    }
    const scroller = cachedScroller;
    if (desired === 0) {
      if (lastChatClearance !== 0 || topPadContainer) restoreChatClearance();
      return;
    }
    if (desired === lastChatClearance && (topPadContainer?.isConnected || scroller?.getAttribute("data-gb-chat-scroller") === "1")) {
      return;
    }
    const prevClearance = lastChatClearance;
    const wasNearBottom = Boolean(
      scroller && scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= Math.max(150, prevClearance + 48)
    );
    const pill = cachedFound.pill;
    const inputWrap = pill.closest("input-container") || pill.closest(".input-area-container");
    let usedPaddingTop = false;
    if (inputWrap && inputWrap.isConnected) {
      const pos = getComputedStyle(inputWrap).position;
      if (pos !== "absolute" && pos !== "fixed") {
        const pillTopBefore = pill.getBoundingClientRect().top;
        if (topPadContainer !== inputWrap) {
          if (topPadContainer) topPadContainer.style.paddingTop = topPadOrig;
          topPadContainer = inputWrap;
          topPadOrig = inputWrap.style.paddingTop || "";
          topPadBasePx = parseFloat(getComputedStyle(inputWrap).paddingTop) || 0;
        }
        inputWrap.style.paddingTop = `${Math.round(topPadBasePx + desired)}px`;
        const pillTopAfter = pill.getBoundingClientRect().top;
        const scrollerBottomAfter = scroller ? scroller.getBoundingClientRect().bottom : 0;
        const topHostTop = topHost.getBoundingClientRect().top;
        const pushedPill = Math.abs(pillTopAfter - pillTopBefore) > 6;
        const stillOverlaps = Boolean(scroller && scrollerBottomAfter > topHostTop + 14);
        if (!pushedPill && !stillOverlaps) {
          usedPaddingTop = true;
          if (scroller) {
            scroller.removeAttribute("data-gb-chat-scroller");
            scroller.style.removeProperty("--gb-chat-clearance");
          }
        } else {
          inputWrap.style.paddingTop = topPadOrig;
          topPadContainer = null;
          topPadOrig = "";
          topPadBasePx = 0;
        }
      }
    }
    if (!usedPaddingTop && scroller) {
      scroller.setAttribute("data-gb-chat-scroller", "1");
      scroller.style.setProperty("--gb-chat-clearance", `${desired}px`);
    }
    lastChatClearance = desired;
    if (scroller && wasNearBottom && desired > prevClearance) {
      scroller.scrollTop += desired - prevClearance;
    }
  }
  function hasUrgentIslandActivityNow() {
    const mcpSignal = hooks.getActiveMcpSignal();
    const active = ctx.activeApprovals();
    return Boolean(
      mcpSignal.active && !mcpSignal.passiveGlow || active.length > 0 || state.detectedConsentCards.length > 0 || state.drawerTab || state.connectorPicker
    );
  }
  function persistDockState(rect, isHome, force = false) {
    if (!rect || cachedFound?.explicit) return;
    const sig = `${Math.round(rect.left)}:${Math.round(rect.top)}:${Math.round(rect.width)}:${isHome ? 1 : 0}`;
    if (!force && sig === lastSavedHandoffSig) return;
    lastSavedHandoffSig = sig;
    saveDockHandoff(rect, isHome);
  }
  function applyBottomRestStyle({
    left,
    top,
    width,
    zIndex,
    opacity = 1,
    pointerEvents = "auto",
    withTransition = false
  }) {
    if (!bottomBaseStyled) {
      bottomHost.style.cssText = "position:fixed;left:0;top:0;margin:0;box-sizing:border-box;transform-origin:50% 50%;will-change:transform,width;";
      bottomBaseStyled = true;
    }
    const shrinking = Boolean(lastStableRect && width < lastStableRect.width - 4);
    const nextTransition = withTransition ? shrinking ? "transform 320ms cubic-bezier(0.22,1,0.36,1), width 320ms cubic-bezier(0.22,1,0.36,1), opacity 180ms ease" : "transform 360ms cubic-bezier(0.32,1.24,0.62,1), width 360ms cubic-bezier(0.32,1.24,0.62,1), opacity 180ms ease" : "none";
    const nextTransform = `translate3d(${left}px,${top}px,0)`;
    const nextWidth = `${width}px`;
    const nextZ = String(zIndex);
    const nextOpacity = String(opacity);
    if (bottomHost.style.transition !== nextTransition) bottomHost.style.transition = nextTransition;
    if (bottomHost.style.transform !== nextTransform) bottomHost.style.transform = nextTransform;
    if (bottomHost.style.width !== nextWidth) bottomHost.style.width = nextWidth;
    if (bottomHost.style.zIndex !== nextZ) bottomHost.style.zIndex = nextZ;
    if (bottomHost.style.opacity !== nextOpacity) bottomHost.style.opacity = nextOpacity;
    if (bottomHost.style.pointerEvents !== pointerEvents) bottomHost.style.pointerEvents = pointerEvents;
  }
  function measureIslandWidth(maxWidth, forceCompact = false) {
    const bar = bottomRoot.querySelector(".gb-bar");
    const domCompact = bar?.getAttribute("data-island-compact") === "true";
    const isCompact = forceCompact || domCompact;
    const brandEl = bar?.querySelector(".gb-brand-pill");
    const extraEl = bar?.querySelector(".gb-island-extra");
    let natural = isCompact ? 142 : 344;
    if (brandEl && extraEl) {
      const bw = brandEl.scrollWidth || brandEl.getBoundingClientRect().width;
      const ew = extraEl.scrollWidth || extraEl.getBoundingClientRect().width;
      if (bw > 20) {
        if (isCompact) {
          natural = Math.ceil(bw + 30);
        } else {
          natural = ew > 4 ? Math.ceil(bw + ew + 28) : Math.ceil(bw + 30);
        }
      }
    } else {
      const leftEl = bar?.querySelector(".gb-bar-left");
      const rightEl = bar?.querySelector(".gb-bar-right");
      if (leftEl) {
        const lw = leftEl.scrollWidth || leftEl.getBoundingClientRect().width;
        const rw = rightEl ? rightEl.scrollWidth || rightEl.getBoundingClientRect().width : 0;
        if (lw > 20) {
          natural = rw > 8 ? Math.ceil(lw + rw + 48) : Math.ceil(lw + 32);
        }
      }
    }
    const minW = isCompact ? Math.min(126, maxWidth) : Math.min(200, maxWidth);
    return Math.round(Math.min(Math.max(natural, minW), maxWidth));
  }
  function cancelShuttle() {
    if (shuttleState.rafId) {
      cancelAnimationFrame(shuttleState.rafId);
      shuttleState.rafId = 0;
    }
    shuttleState.active = false;
  }
  function snapshotBottomRect() {
    const r = bottomHost.getBoundingClientRect();
    if (r.width >= 120 && r.height >= 20 && r.bottom > -20 && r.top < window.innerHeight + 20) {
      return { left: r.left, top: r.top, width: r.width };
    }
    return lastStableRect ? { ...lastStableRect } : null;
  }
  function resolveLiveTarget(targetIsHome) {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    let found = cachedFound;
    const pillRectNow = found?.pill?.isConnected ? found.pill.getBoundingClientRect() : null;
    if (!found?.pill?.isConnected || !isVisibleRect(pillRectNow, 120, 24) || !targetIsHome && pillRectNow.bottom < vh * 0.78) {
      const fresh = findComposerPill(document);
      if (fresh) {
        found = fresh;
        cachedFound = fresh;
      }
    }
    if (targetIsHome) {
      if (paddedContainer) restorePaddedContainer();
      let centerX2 = estimateMainCenterX(document, vw);
      let maxW = Math.min(680, vw - 28);
      if (found?.pill) {
        const pr = found.pill.getBoundingClientRect();
        if (isVisibleRect(pr, 120, 24)) {
          maxW = Math.round(Math.min(Math.max(pr.width, 300), vw - 24));
          const pLeft = Math.round(Math.max(12, Math.min(pr.left, vw - maxW - 12)));
          centerX2 = pLeft + maxW / 2;
        }
      }
      const wantCompact = !state.islandExpanded && !hasUrgentIslandActivityNow();
      const barWidth2 = measureIslandWidth(maxW, wantCompact);
      const barLeft2 = Math.round(Math.max(12, Math.min(centerX2 - barWidth2 / 2, vw - barWidth2 - 12)));
      return { cx: barLeft2 + barWidth2 / 2, top: 14, width: barWidth2, pillSettled: true };
    }
    if (found?.pill) {
      const pill = found.pill;
      let pillRect = pill.getBoundingClientRect();
      if (isVisibleRect(pillRect, 120, 24)) {
        const atBottom = pillRect.bottom >= vh * 0.78;
        if (atBottom) {
          const inputWrap = pill.closest("input-container") || pill.closest(".input-area-container");
          if (inputWrap && vh - pillRect.bottom < 46) {
            if (paddedContainer !== inputWrap || inputWrap.style.paddingBottom !== "48px") {
              if (paddedContainer !== inputWrap) {
                restorePaddedContainer();
                paddedContainer = inputWrap;
                paddedOrigBottom = inputWrap.style.paddingBottom || "";
                inputWrap.setAttribute("data-gb-padded", "1");
              }
              inputWrap.style.paddingBottom = "48px";
              pillRect = pill.getBoundingClientRect();
            }
          }
        }
        const pillWidth = Math.round(Math.min(Math.max(pillRect.width, 300), vw - 24));
        const pillLeft = Math.round(Math.max(12, Math.min(pillRect.left, vw - pillWidth - 12)));
        const bottomTop = atBottom ? Math.round(Math.min(pillRect.bottom + 6, vh - 42)) : Math.round(Math.max(60, vh - 44));
        return {
          cx: pillLeft + pillWidth / 2,
          top: bottomTop,
          width: pillWidth,
          pillSettled: atBottom
        };
      }
    }
    const centerX = estimateMainCenterX(document, vw);
    const barWidth = Math.round(Math.min(720, vw - 28));
    const barLeft = Math.round(Math.max(12, Math.min(centerX - barWidth / 2, vw - barWidth - 12)));
    return {
      cx: barLeft + barWidth / 2,
      top: Math.round(Math.max(60, vh - 44)),
      width: barWidth,
      pillSettled: false
    };
  }
  function startIslandShuttle(targetIsHome) {
    const fromRect = shuttleState.active ? { left: shuttleState.cx - shuttleState.w / 2, top: shuttleState.y, width: shuttleState.w } : lastStableRect || snapshotBottomRect();
    const wasActive = shuttleState.active;
    if (shuttleState.rafId) {
      cancelAnimationFrame(shuttleState.rafId);
      shuttleState.rafId = 0;
    }
    if (!fromRect) {
      shuttleState.active = false;
      return;
    }
    ctx.clearIslandHoverTimer();
    if (targetIsHome) state.islandExpanded = false;
    const barEl = bottomRoot.querySelector(".gb-bar");
    if (barEl) {
      barEl.setAttribute("data-island", String(!targetIsHome));
    }
    shuttleState.active = true;
    shuttleState.targetIsHome = targetIsHome;
    shuttleState.cx = fromRect.left + fromRect.width / 2;
    shuttleState.y = fromRect.top;
    shuttleState.w = fromRect.width;
    shuttleState.startY = fromRect.top;
    shuttleState.compactSwitched = false;
    if (!wasActive) {
      shuttleState.vcx = 0;
      shuttleState.vy = 0;
      shuttleState.vwVel = 0;
    }
    shuttleState.dirY = targetIsHome ? -1 : 1;
    shuttleState.passedTarget = false;
    shuttleState.lastTs = 0;
    shuttleState.elapsedMs = 0;
    shuttleState.holdFrames = wasActive ? 0 : 1;
    bottomBaseStyled = false;
    const startLeft = Math.round(shuttleState.cx - shuttleState.w / 2);
    const startTop = Math.round(shuttleState.y);
    const startWidth = Math.round(shuttleState.w);
    bottomHost.style.cssText = `position:fixed;left:0;top:0;margin:0;box-sizing:border-box;opacity:1;transform-origin:50% 50%;will-change:transform,width;transition:none;z-index:${SHUTTLE_Z};`;
    bottomHost.style.width = `${startWidth}px`;
    bottomHost.style.transform = `translate3d(${startLeft}px,${startTop}px,0)`;
    const kPos = targetIsHome ? 225 : 240;
    const cPos = targetIsHome ? 21 : 20;
    const kW = targetIsHome ? 210 : 220;
    const cW = targetIsHome ? 24.5 : 16.5;
    const step = (ts) => {
      shuttleState.rafId = 0;
      if (!shuttleState.active) return;
      if (shuttleState.holdFrames > 0) {
        shuttleState.holdFrames -= 1;
        shuttleState.lastTs = ts;
        shuttleState.rafId = requestAnimationFrame(step);
        return;
      }
      const target = resolveLiveTarget(shuttleState.targetIsHome);
      const curBar = bottomRoot.querySelector(".gb-bar");
      if (!shuttleState.targetIsHome) {
        if (curBar && curBar.getAttribute("data-island") !== "false") {
          ctx.renderBottom(true);
        }
      } else {
        if (curBar && curBar.getAttribute("data-island") !== "true") {
          ctx.renderBottom(true);
        } else if (!shuttleState.compactSwitched) {
          const spanY = Math.max(1, Math.abs(shuttleState.startY - target.top));
          const progY = Math.max(0, Math.min(1, Math.abs(shuttleState.startY - shuttleState.y) / spanY));
          if (progY >= 0.56 || shuttleState.w <= Math.max(target.width + 130, 270) || shuttleState.elapsedMs >= 160) {
            shuttleState.compactSwitched = true;
            curBar?.removeAttribute("data-shuttle-returning");
            if (!hooks.applyIslandCompactInPlace(true)) {
              ctx.renderBottom(true);
            }
          }
        }
      }
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const rawDt = shuttleState.lastTs ? (ts - shuttleState.lastTs) / 1e3 : 1 / 60;
      shuttleState.lastTs = ts;
      const dt = Math.max(2e-3, Math.min(0.025, rawDt));
      shuttleState.elapsedMs += dt * 1e3;
      const minSafeW = shuttleState.targetIsHome ? Math.max(118, Math.min(fromRect.width, target.width) - 10) : Math.max(124, Math.min(fromRect.width, target.width) - 4);
      const h = dt / 2;
      for (let s = 0; s < 2; s++) {
        shuttleState.vy += (kPos * (target.top - shuttleState.y) - cPos * shuttleState.vy) * h;
        shuttleState.y += shuttleState.vy * h;
        shuttleState.vcx += (kPos * (target.cx - shuttleState.cx) - cPos * shuttleState.vcx) * h;
        shuttleState.cx += shuttleState.vcx * h;
        shuttleState.vwVel += (kW * (target.width - shuttleState.w) - cW * shuttleState.vwVel) * h;
        shuttleState.w += shuttleState.vwVel * h;
      }
      if (shuttleState.dirY > 0) {
        const capY = Math.min(vh - 34, target.top + 11);
        if (shuttleState.y > capY) {
          shuttleState.y = capY;
          if (shuttleState.vy > 0) shuttleState.vy *= -0.05;
        }
        if (shuttleState.y >= target.top) shuttleState.passedTarget = true;
      } else {
        const capY = Math.max(4, target.top - 10);
        if (shuttleState.y < capY) {
          shuttleState.y = capY;
          if (shuttleState.vy < 0) shuttleState.vy *= -0.05;
        }
        if (shuttleState.y <= target.top) shuttleState.passedTarget = true;
      }
      const renderW = Math.max(minSafeW, Math.min(vw - 16, shuttleState.w));
      const renderX = Math.max(8, Math.min(vw - renderW - 8, shuttleState.cx - renderW / 2));
      const renderY = Math.max(4, Math.min(vh - 34, shuttleState.y));
      const speedRatio = Math.min(1, Math.abs(shuttleState.vy) / 3e3);
      const signedOver = shuttleState.passedTarget ? Math.max(-1, Math.min(1, (shuttleState.y - target.top) * shuttleState.dirY / 10)) : 0;
      const sx = 1 - 0.052 * speedRatio + 0.058 * signedOver;
      const sy = 1 + 0.095 * speedRatio - 0.095 * signedOver;
      bottomHost.style.width = `${renderW.toFixed(1)}px`;
      bottomHost.style.transform = `translate3d(${renderX.toFixed(1)}px,${renderY.toFixed(1)}px,0) scale(${sx.toFixed(4)},${sy.toFixed(4)})`;
      const settled = target.pillSettled && Math.abs(target.top - shuttleState.y) < 0.4 && Math.abs(target.cx - shuttleState.cx) < 0.5 && Math.abs(target.width - shuttleState.w) < 0.6 && Math.abs(shuttleState.vy) < 4.5 && Math.abs(shuttleState.vcx) < 4.5 && Math.abs(shuttleState.vwVel) < 4.5;
      if (settled || shuttleState.elapsedMs > 1500) {
        shuttleState.active = false;
        shuttleState.compactSwitched = true;
        ctx.renderBottom(true);
        const finalTarget = resolveLiveTarget(shuttleState.targetIsHome);
        const finalLeft = Math.round(
          Math.max(12, Math.min(finalTarget.cx - finalTarget.width / 2, vw - finalTarget.width - 12))
        );
        lastStableRect = { left: finalLeft, top: finalTarget.top, width: finalTarget.width };
        persistDockState(lastStableRect, shuttleState.targetIsHome, true);
        syncAnchors(false);
        return;
      }
      shuttleState.rafId = requestAnimationFrame(step);
    };
    shuttleState.rafId = requestAnimationFrame(step);
  }
  function syncAnchors(forceRescan = false) {
    const now = performance.now();
    const curPath = location.pathname || "/";
    const pathChanged = curPath !== lastPathname;
    if (pathChanged) {
      ctx.resetHomeDraftKey();
      if (isHomeUrlPath(curPath)) ctx.clearPendingHomeTicket();
      const prevPath = lastPathname;
      lastPathname = curPath;
      forceRescan = true;
      state.glowActiveSince = 0;
      state.lastGlowMeta = null;
      state.glowFade = null;
      hooks.clearGlowFadeTimer();
      state.domMcpCalling = false;
      ctx.ensureRunningPoll();
      if (isHomeUrlPath(prevPath) && !isHomeUrlPath(curPath) && state.pendingHomeActivatedAt > 0 && Date.now() - state.pendingHomeActivatedAt < 10 * 60 * 1e3) {
        ctx.markChatPathActivated(curPath);
        state.pendingHomeActivatedAt = 0;
      } else if (isHomeUrlPath(curPath)) {
        state.pendingHomeActivatedAt = 0;
      }
      ctx.syncConnectorActiveState(false);
      ctx.renderBottom(true);
      if (state.drawerTab) ctx.renderTop();
    }
    if (forceRescan || now - lastMetaScanAt > 1500) {
      ctx.bindSentHomeTicket(curPath);
      lastMetaScanAt = now;
      if (transport.mode === "extension") {
        const detected = detectPageTheme(document);
        if (detected && detected !== state.theme) {
          ctx.setTheme(detected);
        }
      }
      cachedBaseZ = computeSafeZIndex(document);
    }
    const pillStale = !cachedFound?.pill || !cachedFound.pill.isConnected;
    const needDomScan = pathChanged || pillStale || forceRescan && now - lastDomScanAt > 350;
    if (needDomScan) {
      lastDomScanAt = now;
      cachedFound = findComposerPill(document);
    }
    let found = cachedFound;
    if (found?.explicit && found.pill.parentElement) {
      cancelShuttle();
      restorePaddedContainer();
      bottomBaseStyled = false;
      const composer = found.pill;
      if (topHost.parentElement !== composer.parentElement || topHost.nextSibling !== composer) {
        topHost.style.cssText = "width:100%;margin:0 auto 10px;position:relative;z-index:20;";
        composer.parentElement.insertBefore(topHost, composer);
      }
      if (bottomHost.parentElement !== composer.parentElement || composer.nextSibling !== bottomHost) {
        bottomHost.style.cssText = "width:100%;margin:8px auto 0;position:relative;z-index:20;";
        composer.parentElement.insertBefore(bottomHost, composer.nextSibling);
      }
      topRoot.style.removeProperty("--gb-top-max-h");
      if (needDomScan || !cachedModes?.container?.isConnected) {
        cachedModes = findModesInfo(document, null);
      }
      return;
    }
    if (topHost.parentElement !== document.body) document.body.append(topHost);
    if (bottomHost.parentElement !== document.body) document.body.append(bottomHost);
    const baseZ = cachedBaseZ;
    const topZ = baseZ + 4;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    let pillRect = null;
    if (found?.pill) {
      pillRect = found.pill.getBoundingClientRect();
      if (!isVisibleRect(pillRect, 120, 24)) {
        const fresh = findComposerPill(document);
        if (fresh?.pill && fresh.pill !== found.pill) {
          cachedFound = fresh;
          found = fresh;
          pillRect = fresh.pill.getBoundingClientRect();
        } else if (!fresh?.pill) {
          cachedFound = null;
          found = null;
          pillRect = null;
        } else {
          return;
        }
      }
    }
    if (found?.pill && pillRect) {
      const pill = found.pill;
      if (pillResizeObserver && observedPill !== pill) {
        if (observedPill) pillResizeObserver.unobserve(observedPill);
        pillResizeObserver.observe(pill);
        observedPill = pill;
      }
      const modeRefNode = cachedModes?.refBtn || cachedModes?.container;
      const modesInvalid = cachedModes && (!cachedModes.container?.isConnected || cachedModes.refBtn && !cachedModes.refBtn.isConnected || !isVisibleRect(modeRefNode.getBoundingClientRect(), 20, 16));
      const homePathNow = isHomeUrlPath(curPath);
      const needModesRescan = needDomScan || modesInvalid || homePathNow && !cachedModes && now - lastModesScanAt > 90;
      if (needModesRescan) {
        lastModesScanAt = now;
        cachedModes = findModesInfo(document, pillRect);
        cachedHeadingEl = cachedModes ? findHomeHeadingEl(document, pillRect) : null;
      }
      const modes = cachedModes;
      const isHomeMode = isHomePage(document, modes);
      const modeFlipped = hasInitialAnchor && isHomeMode !== lastIsHomeMode;
      lastIsHomeMode = isHomeMode;
      if (!isHomeMode) {
        const inputWrap = pill.closest("input-container") || pill.closest(".input-area-container");
        if (inputWrap && vh - pillRect.bottom < 46) {
          if (paddedContainer !== inputWrap || inputWrap.style.paddingBottom !== "48px") {
            if (paddedContainer !== inputWrap) {
              restorePaddedContainer();
              paddedContainer = inputWrap;
              paddedOrigBottom = inputWrap.style.paddingBottom || "";
              inputWrap.setAttribute("data-gb-padded", "1");
            }
            inputWrap.style.paddingBottom = "48px";
            pillRect = pill.getBoundingClientRect();
          }
        }
      } else if (paddedContainer) {
        restorePaddedContainer();
        pillRect = pill.getBoundingClientRect();
      }
      const pillWidth = Math.round(Math.min(Math.max(pillRect.width, 300), vw - 24));
      const pillLeft = Math.round(Math.max(12, Math.min(pillRect.left, vw - pillWidth - 12)));
      const centerX = pillLeft + pillWidth / 2;
      let barWidth;
      let barLeft;
      let bottomTop;
      let nextTopCss;
      let maxDrawerH;
      if (isHomeMode) {
        const drawerTop = 60;
        const drawerWidth = Math.round(Math.min(Math.max(pillWidth, 520), vw - 28));
        const drawerLeft = Math.round(Math.max(12, Math.min(centerX - drawerWidth / 2, vw - drawerWidth - 12)));
        maxDrawerH = Math.max(200, Math.min(480, Math.floor(vh - drawerTop - 22)));
        nextTopCss = `position:fixed;left:${drawerLeft}px;top:${drawerTop}px;width:${drawerWidth}px;z-index:${topZ};margin:0;box-sizing:border-box;pointer-events:none;`;
      } else {
        const topBottom = Math.round(Math.min(Math.max(58, vh - pillRect.top + 10), Math.max(58, vh - 190)));
        maxDrawerH = Math.max(160, Math.min(480, Math.floor(vh - topBottom - 16)));
        nextTopCss = `position:fixed;left:${pillLeft}px;bottom:${topBottom}px;width:${pillWidth}px;z-index:${topZ};margin:0;box-sizing:border-box;pointer-events:none;`;
      }
      if (topHost.style.cssText !== nextTopCss) topHost.style.cssText = nextTopCss;
      if (topRoot.style.getPropertyValue("--gb-top-max-h") !== `${maxDrawerH}px`) {
        topRoot.style.setProperty("--gb-top-max-h", `${maxDrawerH}px`);
      }
      if (!handoffChecked && !hasInitialAnchor) {
        handoffChecked = true;
        const handoff = consumeDockHandoff(isHomeMode);
        if (handoff) {
          lastStableRect = { left: handoff.left, top: handoff.top, width: handoff.width };
          hasInitialAnchor = true;
          startIslandShuttle(isHomeMode);
          syncChatBottomClearance();
          return;
        }
      }
      if (modeFlipped) {
        startIslandShuttle(isHomeMode);
      } else if (!shuttleState.active) {
        const barEl = bottomRoot.querySelector(".gb-bar");
        if (barEl && barEl.getAttribute("data-island") !== String(isHomeMode)) {
          ctx.renderBottom(true);
        }
        if (isHomeMode) {
          barWidth = measureIslandWidth(pillWidth);
          barLeft = Math.round(Math.max(12, Math.min(centerX - barWidth / 2, vw - barWidth - 12)));
          bottomTop = 14;
        } else {
          barWidth = pillWidth;
          barLeft = pillLeft;
          const atBottom = pillRect.bottom >= vh * 0.78;
          bottomTop = atBottom ? Math.round(Math.min(pillRect.bottom + 6, vh - 42)) : Math.round(Math.max(60, vh - 44));
        }
        applyBottomRestStyle({
          left: barLeft,
          top: bottomTop,
          width: barWidth,
          zIndex: baseZ,
          opacity: 1,
          pointerEvents: "auto",
          withTransition: hasInitialAnchor
        });
        lastStableRect = { left: barLeft, top: bottomTop, width: barWidth };
        persistDockState(lastStableRect, isHomeMode);
      }
      if (!hasInitialAnchor) {
        requestAnimationFrame(() => {
          hasInitialAnchor = true;
        });
      }
      syncChatBottomClearance();
    } else {
      restorePaddedContainer();
      restoreChatClearance();
      const homeUrl = isHomePage(document, null);
      const modeFlipped = hasInitialAnchor && homeUrl !== lastIsHomeMode;
      lastIsHomeMode = homeUrl;
      const centerX = estimateMainCenterX(document, vw);
      if (homeUrl) {
        const drawerWidth = Math.round(Math.min(680, vw - 28));
        const drawerLeft = Math.round(Math.max(12, Math.min(centerX - drawerWidth / 2, vw - drawerWidth - 12)));
        topHost.style.cssText = `position:fixed;left:${drawerLeft}px;top:60px;width:${drawerWidth}px;z-index:${topZ};pointer-events:none;`;
        topRoot.style.setProperty("--gb-top-max-h", `${Math.max(200, Math.min(480, vh - 82))}px`);
      } else {
        const barWidth = Math.round(Math.min(720, vw - 28));
        const barLeft = Math.round(Math.max(12, Math.min(centerX - barWidth / 2, vw - barWidth - 12)));
        topHost.style.cssText = `position:fixed;left:${barLeft}px;bottom:58px;width:${barWidth}px;z-index:${topZ};pointer-events:none;`;
        topRoot.style.setProperty("--gb-top-max-h", "468px");
      }
      if (!handoffChecked && !hasInitialAnchor && homeUrl) {
        handoffChecked = true;
        const handoff = consumeDockHandoff(true);
        if (handoff) {
          lastStableRect = { left: handoff.left, top: handoff.top, width: handoff.width };
          hasInitialAnchor = true;
          startIslandShuttle(true);
          return;
        }
      }
      if (modeFlipped) {
        startIslandShuttle(homeUrl);
      } else if (!shuttleState.active) {
        const barEl = bottomRoot.querySelector(".gb-bar");
        if (barEl && barEl.getAttribute("data-island") !== String(homeUrl)) {
          ctx.renderBottom(true);
        }
        if (homeUrl) {
          const barWidth = measureIslandWidth(Math.min(680, vw - 28));
          const barLeft = Math.round(Math.max(12, Math.min(centerX - barWidth / 2, vw - barWidth - 12)));
          applyBottomRestStyle({
            left: barLeft,
            top: 14,
            width: barWidth,
            zIndex: baseZ,
            opacity: 1,
            pointerEvents: "auto",
            withTransition: hasInitialAnchor
          });
          lastStableRect = { left: barLeft, top: 14, width: barWidth };
          persistDockState(lastStableRect, true);
          if (!hasInitialAnchor) {
            requestAnimationFrame(() => {
              hasInitialAnchor = true;
            });
          }
        } else {
          const barWidth = Math.round(Math.min(720, vw - 28));
          const barLeft = Math.round(Math.max(12, Math.min(centerX - barWidth / 2, vw - barWidth - 12)));
          const bottomTop = Math.round(Math.max(60, vh - 46));
          applyBottomRestStyle({
            left: barLeft,
            top: bottomTop,
            width: barWidth,
            zIndex: baseZ,
            opacity: hasInitialAnchor ? 1 : 0,
            pointerEvents: hasInitialAnchor ? "auto" : "none",
            withTransition: hasInitialAnchor
          });
          if (hasInitialAnchor) {
            lastStableRect = { left: barLeft, top: bottomTop, width: barWidth };
            persistDockState(lastStableRect, false);
          }
        }
      }
    }
  }
  function scheduleTrack(durationMs = 320, rescanFirst = false) {
    if (ctx.isDestroyed() || document.hidden) return;
    if (rescanFirst) syncAnchors(true);
    const endAt = performance.now() + durationMs;
    if (endAt > trackUntil) trackUntil = endAt;
    if (trackRaf) return;
    const tick = () => {
      if (ctx.isDestroyed() || document.hidden) {
        trackRaf = 0;
        return;
      }
      syncAnchors(false);
      if (performance.now() < trackUntil) {
        trackRaf = requestAnimationFrame(tick);
      } else {
        trackRaf = 0;
      }
    };
    trackRaf = requestAnimationFrame(tick);
  }
  routeWatchTimer = setInterval(() => {
    if (ctx.isDestroyed() || document.hidden) return;
    if ((location.pathname || "/") !== lastPathname) {
      scheduleTrack(620, true);
    }
  }, 220);
  function cancelTrackRaf() {
    if (trackRaf) {
      cancelAnimationFrame(trackRaf);
      trackRaf = 0;
    }
  }
  function getCachedPill() {
    return cachedFound?.pill || null;
  }
  function isExplicitComposer() {
    return Boolean(cachedFound?.explicit);
  }
  function isShuttleActive() {
    return Boolean(shuttleState.active);
  }
  function getLastIsHomeMode() {
    return lastIsHomeMode;
  }
  function getLastPathname() {
    return lastPathname;
  }
  function getShuttleState() {
    return shuttleState;
  }
  function getShuttlePersistRect() {
    return shuttleState.active ? { left: shuttleState.cx - shuttleState.w / 2, top: shuttleState.y, width: shuttleState.w } : lastStableRect || snapshotBottomRect();
  }
  function cleanupAnchorTimers() {
    pillResizeObserver?.disconnect();
    topResizeObserver?.disconnect();
    cancelTrackRaf();
    cancelShuttle();
    if (routeWatchTimer) {
      clearInterval(routeWatchTimer);
      routeWatchTimer = null;
    }
  }
  return {
    restorePaddedContainer,
    restoreChatClearance,
    syncChatBottomClearance,
    hasUrgentIslandActivityNow,
    persistDockState,
    applyBottomRestStyle,
    measureIslandWidth,
    cancelShuttle,
    snapshotBottomRect,
    resolveLiveTarget,
    startIslandShuttle,
    syncAnchors,
    scheduleTrack,
    cancelTrackRaf,
    getCachedPill,
    isExplicitComposer,
    isShuttleActive,
    getLastIsHomeMode,
    getLastPathname,
    getShuttleState,
    getShuttlePersistRect,
    cleanupAnchorTimers
  };
}

// src/overlay/island_bar.js
function createIslandBarController(ctx) {
  const { state, transport, bottomRoot, particleLayer } = ctx;
  let recentCallTimer = null;
  let recentCallFadeTimer = null;
  let glowFadeTimer = null;
  function clearGlowFadeTimer() {
    if (glowFadeTimer) {
      clearTimeout(glowFadeTimer);
      glowFadeTimer = null;
    }
  }
  const anchor = createIslandAnchorController(ctx, {
    getActiveMcpSignal: () => getActiveMcpSignal(),
    applyIslandCompactInPlace: (compact) => applyIslandCompactInPlace(compact),
    clearGlowFadeTimer
  });
  function applyIslandCompactInPlace(compact) {
    const curBar = bottomRoot.querySelector(".gb-bar");
    const extraEl = curBar?.querySelector(".gb-island-extra");
    if (!curBar || !extraEl || curBar.getAttribute("data-island") !== "true") return false;
    curBar.setAttribute("data-island-compact", String(compact));
    curBar.setAttribute("aria-expanded", String(!compact));
    curBar.setAttribute("aria-label", compact ? tr8("overlay.barAriaCompact") : tr8("overlay.barAria"));
    if (compact) {
      curBar.setAttribute("role", "button");
      curBar.setAttribute("tabindex", "0");
    } else {
      curBar.removeAttribute("role");
      curBar.removeAttribute("tabindex");
    }
    extraEl.setAttribute("aria-hidden", String(compact));
    return true;
  }
  function setIslandExpanded(nextExpanded) {
    const val = Boolean(nextExpanded);
    if (state.islandExpanded === val) return;
    state.islandExpanded = val;
    const islandMode = !anchor.isExplicitComposer() && anchor.getLastIsHomeMode();
    if (islandMode && !anchor.getShuttleState().active && !anchor.hasUrgentIslandActivityNow()) {
      if (applyIslandCompactInPlace(!val)) {
        anchor.syncAnchors(false);
        return;
      }
    }
    renderBottom();
  }
  function closeDrawerWithSmoothIsland() {
    state.drawerTab = null;
    state.moreSettingsOpen = false;
    state.projectMenuOpen = false;
    state.riskConfirm = null;
    state.workspaceAddForm = null;
    state.removingProjectConfirmId = null;
    state.connectorPicker = null;
    const shouldSmoothCollapse = Boolean(
      anchor.getLastIsHomeMode() && !ctx.getIslandHovered() && !state.islandExpanded && !anchor.isExplicitComposer() && !anchor.getShuttleState().active
    );
    if (shouldSmoothCollapse) {
      state.islandExpanded = true;
      ctx.renderAll();
      requestAnimationFrame(() => {
        if (!ctx.isDestroyed() && !ctx.getIslandHovered() && !state.drawerTab && !state.connectorPicker) setIslandExpanded(false);
      });
      return;
    }
    ctx.renderAll();
  }
  function openOrToggleDrawer(tab) {
    if (state.drawerTab === tab) {
      closeDrawerWithSmoothIsland();
      return;
    }
    state.drawerTab = tab;
    state.moreSettingsOpen = false;
    state.projectMenuOpen = false;
    state.riskConfirm = null;
    state.workspaceAddForm = null;
    state.removingProjectConfirmId = null;
    state.connectorPicker = null;
    if (tab === "records" || tab === "notes") {
      ctx.refreshAll(false, true);
    }
    ctx.renderAll();
  }
  function isCurrentSessionItem(item) {
    return !item?.sessionPath || item.sessionPath === (location.pathname || "/");
  }
  function getLegacyRunningApproval() {
    if (Array.isArray(state.dashboard?.activeCalls)) return null;
    return state.approvals.find((item) => item.status === "running" && isCurrentSessionItem(item));
  }
  function triggerRecentMcpGlow(action, risk = "normal", durationMs = 4800, summary = "", sessionPath = null) {
    const now = Date.now();
    const fadeMs = Math.min(RECENT_CALL_FADE_MS, Math.max(400, Math.floor(durationMs * 0.35)));
    const fadeAt = now + Math.max(800, durationMs - fadeMs);
    const until = fadeAt + fadeMs;
    state.recentMcpCall = {
      action,
      risk,
      summary: String(summary || "").trim(),
      sessionPath,
      fadeAt,
      fadeMs,
      until
    };
    clearTimeout(recentCallFadeTimer);
    clearTimeout(recentCallTimer);
    recentCallFadeTimer = setTimeout(() => {
      if (state.recentMcpCall && Date.now() >= state.recentMcpCall.fadeAt && Date.now() < state.recentMcpCall.until) {
        renderBottom();
      }
    }, Math.max(0, fadeAt - now) + 20);
    recentCallTimer = setTimeout(() => {
      if (state.recentMcpCall && Date.now() >= state.recentMcpCall.until) {
        state.recentMcpCall = null;
        renderBottom();
      }
    }, Math.max(0, until - now) + 60);
  }
  function getActiveMcpSignal() {
    const dash = state.dashboard;
    const activeCalls = Array.isArray(dash?.activeCalls) ? dash.activeCalls.filter((call) => call && isCurrentSessionItem(call)) : [];
    if (activeCalls.length > 0) {
      const stoppable = activeCalls.find((call) => call.stoppable && call.id);
      const first = stoppable || activeCalls[0];
      const act = first?.action || first?.tool || "";
      return {
        active: true,
        mode: "running",
        risk: isHighRiskItem2({ action: act, risk: first?.risk }) ? "high" : "normal",
        label: formatLiveCallLabel(act, first?.summary || first?.command || ""),
        stopCallId: stoppable ? stoppable.id : null
      };
    }
    const runningApp = getLegacyRunningApproval();
    if (runningApp) {
      const appDetail = runningApp.command || (Array.isArray(runningApp.targets) && runningApp.targets[0] ? String(runningApp.targets[0]) : "");
      return {
        active: true,
        mode: "running",
        risk: isHighRiskItem2(runningApp) ? "high" : "normal",
        label: formatLiveCallLabel(runningApp.action, appDetail)
      };
    }
    if (state.domMcpCalling) {
      return {
        active: true,
        mode: "running",
        risk: "normal",
        label: tr8("overlay.mcpCalling")
      };
    }
    const pendingApp = state.approvals.find((a) => a.status === "pending");
    if (pendingApp) {
      return {
        active: true,
        mode: "pending",
        risk: isHighRiskItem2(pendingApp) ? "high" : "normal",
        label: null
      };
    }
    if (state.detectedConsentCards.length > 0) {
      const hasRisky = state.detectedConsentCards.some((c) => c.risky);
      return {
        active: true,
        mode: "pending",
        risk: hasRisky ? "high" : "normal",
        label: null
      };
    }
    if (state.recentMcpCall && isCurrentSessionItem(state.recentMcpCall) && Date.now() < state.recentMcpCall.until) {
      const now = Date.now();
      const fading = Number.isFinite(state.recentMcpCall.fadeAt) && now >= state.recentMcpCall.fadeAt;
      const fadeElapsedMs = fading ? Math.max(0, now - state.recentMcpCall.fadeAt) : 0;
      return {
        active: true,
        mode: "running",
        risk: state.recentMcpCall.risk || "normal",
        label: formatLiveCallLabel(state.recentMcpCall.action, state.recentMcpCall.summary),
        fading,
        fadeElapsedMs
      };
    }
    const latestAct = state.activities[0];
    if (!Array.isArray(dash?.activeCalls) && latestAct?.status === "running" && isCurrentSessionItem(latestAct)) {
      const ageMs = latestAct.createdAt ? Date.now() - Date.parse(latestAct.createdAt) : 0;
      if (!Number.isFinite(ageMs) || ageMs < 5 * 60 * 1e3) {
        return {
          active: true,
          mode: "running",
          risk: isHighRiskItem2(latestAct) ? "high" : "normal",
          label: formatLiveCallLabel(latestAct.action, latestAct.summary)
        };
      }
    }
    if (ctx.isConnectorActiveNow()) {
      return {
        active: true,
        mode: "pending",
        risk: "normal",
        label: null,
        passiveGlow: true
      };
    }
    return { active: false, mode: "idle", risk: "normal", label: null };
  }
  function renderBottom(skipSync = false) {
    const dash = state.dashboard;
    const svcState = state.transportError ? "error" : !dash ? "loading" : dash.service?.state === "ready" ? "ready" : "offline";
    const active = ctx.activeApprovals();
    const mcpSignal = getActiveMcpSignal();
    const hasPoppedCard = Boolean(
      state.drawerTab || state.connectorPicker || active.length > 0 && !state.cardMinimized || state.detectedConsentCards.length > 0 && !state.webCardMinimized
    );
    const dotState = svcState === "ready" && mcpSignal.active ? mcpSignal.risk === "high" ? "calling-high" : hasPoppedCard ? "calling-paused" : "calling" : svcState;
    const islandMode = !anchor.isExplicitComposer() && anchor.getLastIsHomeMode();
    const visualIsland = anchor.getShuttleState().active && anchor.getShuttleState().holdFrames > 0 ? !anchor.getShuttleState().targetIsHome : islandMode;
    const hasUrgentIslandActivity = Boolean(
      mcpSignal.active && !mcpSignal.passiveGlow || active.length > 0 || state.detectedConsentCards.length > 0 || state.drawerTab || state.connectorPicker
    );
    const isShuttleReturning = Boolean(
      anchor.getShuttleState().active && anchor.getShuttleState().targetIsHome && anchor.getShuttleState().holdFrames === 0 && !anchor.getShuttleState().compactSwitched && !state.islandExpanded && !hasUrgentIslandActivity
    );
    const islandCompact = Boolean(
      visualIsland && !isShuttleReturning && !state.islandExpanded && !hasUrgentIslandActivity
    );
    const dotAbsorbing = Boolean(state.dotAbsorbUntil && performance.now() < state.dotAbsorbUntil);
    const statusDotEl = el4("span", {
      class: "gb-dot",
      "data-s": dotState,
      "data-absorb": dotAbsorbing ? "true" : null
    });
    const statusTextEl = svcState === "offline" ? el4("span", { style: "color:var(--warn);font-weight:450;", text: tr8("overlay.barOffline") }) : svcState === "error" ? el4("span", { style: "color:var(--danger);font-weight:450;", text: tr8("overlay.barDisconnected") }) : null;
    const midExtras = [];
    if (mcpSignal.active && mcpSignal.label) {
      const livePill = el4(
        "span",
        {
          class: "gb-bar-live",
          "data-action": "open-records-live",
          "data-risk": mcpSignal.risk,
          "data-fading": mcpSignal.fading ? "true" : null,
          title: mcpSignal.fading ? tr8("overlay.barDoneHint", { label: mcpSignal.label }) : tr8("overlay.barCallingHint", { label: mcpSignal.label })
        },
        [el4("span", { class: "gb-bar-live-text", text: mcpSignal.label })]
      );
      if (mcpSignal.fading && Number.isFinite(mcpSignal.fadeElapsedMs)) {
        livePill.style.animationDelay = `-${(mcpSignal.fadeElapsedMs / 1e3).toFixed(3)}s`;
      }
      if (mcpSignal.stopCallId && typeof transport.stopCall === "function") {
        const stopping = state.stoppingCallIds.has(mcpSignal.stopCallId);
        const stopBtn = el4(
          "button",
          {
            type: "button",
            class: "gb-stop-pill",
            disabled: stopping,
            "data-call-id": mcpSignal.stopCallId,
            title: stopping ? tr8("overlay.barStoppingCmd") : tr8("overlay.barStopCmd"),
            "aria-label": stopping ? tr8("overlay.barStoppingShort") : tr8("overlay.barStopCmd")
          },
          stopping ? [el4("span", { text: "…" })] : [el4("span", { class: "gb-stop-sq", "aria-hidden": "true" })]
        );
        stopBtn.addEventListener("click", (event) => {
          if (!ctx.isTrustedClick(event)) return;
          ctx.submitStopCall(mcpSignal.stopCallId);
        });
        midExtras.push(
          el4("span", { class: "gb-bar-live-group", "data-risk": mcpSignal.risk }, [livePill, stopBtn])
        );
      } else {
        midExtras.push(livePill);
      }
    }
    const needsPair = svcState === "ready" && dash?.enforcement === "active" && (dash?.connections?.length ?? 0) === 0;
    if (svcState === "error" || svcState === "offline" || needsPair) {
      const guideBtn = el4(
        "button",
        {
          type: "button",
          class: "gb-bar-btn",
          "data-tone": "cobalt",
          "data-active": String(state.drawerTab === "setup")
        },
        [svgIcon("terminal", 12), el4("span", { text: needsPair ? tr8("overlay.barPairGemini") : tr8("overlay.barConnectLocal") })]
      );
      guideBtn.addEventListener("click", () => openOrToggleDrawer("setup"));
      midExtras.push(el4("span", { class: "gb-bar-sep", "aria-hidden": "true" }), guideBtn);
    }
    if (active.length > 0) {
      const pendingBtn = el4("button", {
        type: "button",
        class: "gb-bar-btn",
        "data-tone": "cobalt",
        text: tr8("overlay.barPendingCount", { count: active.length })
      });
      pendingBtn.addEventListener("click", () => {
        state.cardMinimized = !state.cardMinimized;
        ctx.renderAll();
      });
      midExtras.push(pendingBtn);
    }
    if (state.detectedConsentCards.length > 0) {
      const count = state.detectedConsentCards.length;
      const consentChip = el4("button", {
        type: "button",
        class: "gb-bar-btn",
        "data-tone": "warn",
        text: count > 1 ? tr8("overlay.barWebConsentCount", { count }) : tr8("overlay.webConsentBadge")
      });
      consentChip.addEventListener("click", () => {
        if (state.drawerTab) {
          state.drawerTab = null;
          state.webCardMinimized = false;
        } else {
          state.webCardMinimized = !state.webCardMinimized;
        }
        ctx.renderTop();
        renderBottom();
      });
      midExtras.push(consentChip);
    }
    const right = el4("div", { class: "gb-bar-right" });
    if (svcState === "ready" && !needsPair) {
      const isActivated = ctx.isConnectorActiveNow();
      const targetConnName = ctx.effectiveConnectorName();
      const compactActivated = isActivated && !state.activatingConnector;
      const morphElapsed = state.activateMorph ? Math.max(0, performance.now() - state.activateMorph.startedAt) : Infinity;
      const isMorphing = Boolean(compactActivated && state.activateMorph && morphElapsed < state.activateMorph.durationMs);
      let activateContent;
      if (isMorphing) {
        const delayStr = `-${(morphElapsed / 1e3).toFixed(3)}s`;
        const plugWrap = el4("span", { class: "gb-act-plug", "aria-hidden": "true" }, [svgIcon("plug", 13)]);
        plugWrap.style.animationDelay = delayStr;
        const dotEl = el4("span", { class: "gb-act-dot", "aria-hidden": "true" });
        dotEl.style.animationDelay = delayStr;
        const checkSvg = svgIcon("check", 13);
        const checkPath = checkSvg.querySelector?.("path");
        if (checkPath) checkPath.style.animationDelay = delayStr;
        const checkWrap = el4("span", { class: "gb-act-check", "aria-hidden": "true" }, [checkSvg]);
        checkWrap.style.animationDelay = delayStr;
        activateContent = [el4("span", { class: "gb-act-morph" }, [plugWrap, dotEl, checkWrap])];
      } else if (compactActivated) {
        activateContent = [svgIcon("check", 13)];
      } else {
        activateContent = [
          svgIcon(isActivated ? "check" : "plug", 13),
          el4("span", { text: state.activatingConnector ? tr8("overlay.barActivating") : tr8("overlay.barActivate") })
        ];
      }
      const activateBtn = el4(
        "button",
        {
          type: "button",
          class: compactActivated ? "gb-bar-btn gb-bar-icon-btn" : "gb-bar-btn",
          "data-action": "activate-connector",
          "data-tone": isActivated ? "ok" : "cobalt",
          "data-activated": String(isActivated),
          "data-morphing": isMorphing ? "true" : null,
          disabled: state.activatingConnector,
          title: isActivated ? tr8("overlay.barActivatedTitle", { name: targetConnName }) : dash?.capabilities?.sessionTickets ? tr8("overlay.barActivateWithTicketTitle") : tr8("overlay.barAttachTitle", { name: targetConnName }),
          "aria-label": isActivated ? tr8("overlay.barDeactivateAria", { name: targetConnName }) : tr8("overlay.barActivateAria", { name: targetConnName })
        },
        activateContent
      );
      if (isMorphing) {
        activateBtn.style.animationDelay = `-${(morphElapsed / 1e3).toFixed(3)}s`;
      }
      activateBtn.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        if (ctx.isConnectorActiveNow()) ctx.triggerDeactivateConnector();
        else ctx.triggerActivateConnector();
      });
      right.append(activateBtn);
      if (dash?.capabilities?.sessionTickets && transport.chatTicket) {
        const fill = el4(
          "button",
          {
            type: "button",
            class: "gb-bar-btn gb-bar-icon-btn",
            "data-action": "fill-chat-ticket",
            "aria-label": tr8("overlay.barFillTicket"),
            title: tr8("overlay.barFillTicketTitle")
          },
          [svgIcon("key", 13)]
        );
        fill.addEventListener("click", (event) => {
          if (transport.mode === "extension" && !event.isTrusted) return;
          ctx.fillCurrentChatTicket(location.pathname, state.selectedConnectionId).catch((err) => ctx.showToast(err.message, "error"));
        });
        right.append(fill);
      }
      if (typeof transport.enqueueNote === "function") {
        const curBarPath = location.pathname || "/";
        const queuedNotes = (Array.isArray(dash?.ownerNotes) ? dash.ownerNotes : []).filter((n) => {
          if (n.status !== "queued") return false;
          if (n.scope === "session" && n.sessionPath && !isHomeUrlPath(curBarPath)) {
            return n.sessionPath === curBarPath;
          }
          return true;
        });
        const hasQueuedSteer = queuedNotes.some((n) => n.mode === "steer");
        const shownNoteCount = ctx.syncNoteCountDisplay(queuedNotes.length, hasQueuedSteer);
        const countTicking = Boolean(
          shownNoteCount > 0 && state.noteCountTickAt && performance.now() - state.noteCountTickAt < 300
        );
        const noteTone = hasQueuedSteer || shownNoteCount > 0 && state.noteCountTone === "warn" ? "warn" : shownNoteCount > 0 ? "cobalt" : null;
        const notesBtn = el4(
          "button",
          {
            type: "button",
            class: "gb-bar-btn gb-bar-icon-btn",
            "data-action": "open-notes",
            "data-active": String(state.drawerTab === "notes"),
            "data-tone": noteTone,
            "aria-label": shownNoteCount > 0 ? tr8("overlay.barNotesAriaCount", { count: shownNoteCount }) : tr8("overlay.drawerNotes"),
            title: shownNoteCount > 0 ? tr8("overlay.barNotesTitleCount", { count: shownNoteCount }) : tr8("overlay.barNotesTitle")
          },
          shownNoteCount > 0 ? [
            svgIcon("message", 13),
            el4("span", {
              class: "gb-bar-count",
              "data-tick": countTicking ? "true" : null,
              text: String(shownNoteCount)
            })
          ] : [svgIcon("message", 13)]
        );
        notesBtn.addEventListener("click", () => openOrToggleDrawer("notes"));
        right.append(notesBtn);
      }
      let settingsLabel = tr8("overlay.barSettings");
      let settingsIcon = "sliders";
      let settingsTone = null;
      let settingsTitle = tr8("overlay.barSettingsTitle");
      if (state.selectedProjectId && dash) {
        const proj = dash.projects.find((p) => p.id === state.selectedProjectId);
        const summary = describePolicySummary2(state.policyBaseline || state.policyDraft, proj, dash.plugins ?? []);
        const curSess = ctx.currentChatSession(dash);
        const sessBadge = curSess?.mode && curSess.mode !== "inherit" && SESSION_MODE_BADGE_KEYS[curSess.mode] ? tr8(SESSION_MODE_BADGE_KEYS[curSess.mode]) : "";
        settingsLabel = sessBadge ? `${state.selectedProjectId} · ${sessBadge}` : state.selectedProjectId;
        if (curSess?.mode === "disabled") {
          settingsTone = "warn";
          settingsIcon = "shield";
        } else if (curSess?.mode && curSess.mode !== "inherit") {
          settingsTone = "cobalt";
          settingsIcon = "shield";
        } else if (summary.mode === "auto") {
          settingsTone = "auto";
          settingsIcon = "bolt";
        } else if (summary.elevated) {
          settingsTone = "auto";
          settingsIcon = "sliders";
        } else if (summary.mode === "approve") {
          settingsIcon = "shield";
        }
        const modeDesc = summary.detail || summary.barLabel;
        settingsTitle = modeDesc ? `${state.selectedProjectId} · ${modeDesc}` : state.selectedProjectId;
        if (sessBadge) settingsTitle = tr8("overlay.barSettingsSessionPrefix", { badge: sessBadge, title: settingsTitle });
      } else if (dash && dash.projects.length === 0 && ctx.canAddWorkspace(dash)) {
        settingsLabel = tr8("overlay.addWorkspaceBtn");
        settingsTitle = tr8("overlay.barAddFirstWsTitle");
      }
      const hasUpdateDot = ctx.hasPendingUpdateBanner();
      if (hasUpdateDot) {
        const latestLabel = state.updateInfo?.latestTag || `v${state.updateInfo?.latestVersion}`;
        settingsTitle = tr8("overlay.barUpdateSuffix", { title: settingsTitle, tag: latestLabel });
      }
      const settingsBtn = el4(
        "button",
        {
          type: "button",
          class: "gb-bar-btn",
          "data-action": "open-settings",
          "data-active": String(state.drawerTab === "settings"),
          "data-tone": settingsTone,
          "data-has-update": hasUpdateDot ? "true" : null,
          title: settingsTitle,
          "aria-label": settingsTitle
        },
        [
          svgIcon(settingsIcon, 13),
          el4("span", { class: "gb-bar-btn-text-cap", text: settingsLabel }),
          hasUpdateDot ? el4("span", { class: "gb-update-dot", "aria-hidden": "true" }) : null
        ]
      );
      settingsBtn.addEventListener("click", () => openOrToggleDrawer("settings"));
      right.append(settingsBtn);
    }
    let barNode;
    if (visualIsland) {
      const brandTitle = svcState === "offline" ? tr8("overlay.islandHintOffline") : svcState === "error" ? tr8("overlay.islandHintDisconnected") : tr8("overlay.islandHintDefault");
      const brandPill = el4("span", { class: "gb-brand-pill", title: brandTitle }, [
        el4("span", { text: "智枢" })
      ]);
      const extraChildren = [statusDotEl, statusTextEl, ...midExtras];
      if (right.children.length > 0) {
        extraChildren.push(el4("span", { class: "gb-island-sep", "aria-hidden": "true" }), right);
      }
      const islandExtra = el4(
        "div",
        {
          class: "gb-island-extra",
          "aria-hidden": String(islandCompact)
        },
        extraChildren
      );
      barNode = el4(
        "div",
        {
          class: "gb-bar",
          role: islandCompact ? "button" : null,
          tabindex: islandCompact ? "0" : null,
          "aria-label": islandCompact ? tr8("overlay.barAriaCompact") : tr8("overlay.barAria"),
          "aria-expanded": String(!islandCompact),
          "data-island": "true",
          "data-island-compact": String(islandCompact),
          "data-shuttle-returning": isShuttleReturning ? "true" : null
        },
        [brandPill, islandExtra]
      );
      barNode.addEventListener("click", (ev) => {
        if (barNode.getAttribute("data-island-compact") !== "true") return;
        ev.stopPropagation();
        ctx.clearIslandHoverTimer();
        setIslandExpanded(true);
      });
      barNode.addEventListener("keydown", (ev) => {
        if (barNode.getAttribute("data-island-compact") !== "true") return;
        if (ev.key === "Enter" || ev.key === " ") {
          ev.preventDefault();
          ev.stopPropagation();
          ctx.clearIslandHoverTimer();
          setIslandExpanded(true);
        }
      });
    } else {
      const canOpenRecordsFromBar = svcState === "ready" && !needsPair;
      const idleHint = canOpenRecordsFromBar && midExtras.length === 0 ? el4("span", { class: "gb-bar-records-hint", "aria-hidden": "true", text: tr8("overlay.barRecordsHint") }) : null;
      const left = el4(
        "div",
        {
          class: "gb-bar-left",
          "data-records-trigger": canOpenRecordsFromBar ? "true" : null,
          "data-active": canOpenRecordsFromBar ? String(state.drawerTab === "records") : null,
          role: canOpenRecordsFromBar ? "button" : null,
          tabindex: canOpenRecordsFromBar ? "0" : null,
          title: canOpenRecordsFromBar ? tr8("overlay.barRecordsClickTitle") : null,
          "aria-label": canOpenRecordsFromBar ? tr8("overlay.viewRecords") : null
        },
        [
          el4("span", { class: "gb-brand-pill" }, [statusDotEl, statusTextEl]),
          ...midExtras,
          idleHint
        ]
      );
      if (canOpenRecordsFromBar) {
        left.addEventListener("click", (ev) => {
          if (ev.target?.closest?.("button")) return;
          openOrToggleDrawer("records");
        });
        left.addEventListener("keydown", (ev) => {
          if (ev.target !== left) return;
          if (ev.key === "Enter" || ev.key === " ") {
            ev.preventDefault();
            openOrToggleDrawer("records");
          }
        });
      }
      const barChildren = right.children.length > 0 ? [left, el4("span", { class: "gb-island-sep", "aria-hidden": "true" }), right] : [left];
      barNode = el4(
        "div",
        {
          class: "gb-bar",
          "data-island": "false",
          "data-island-compact": "false"
        },
        barChildren
      );
    }
    let glowPhase = "off";
    let glowMode = "idle";
    let glowRisk = "normal";
    let glowFadeDelay = "0s";
    const nowPerf = performance.now();
    if (mcpSignal.active) {
      if (!state.glowActiveSince) state.glowActiveSince = nowPerf;
      if (state.glowFade) {
        state.glowFade = null;
        clearTimeout(glowFadeTimer);
        glowFadeTimer = null;
      }
      state.lastGlowMeta = { mode: mcpSignal.mode, risk: mcpSignal.risk };
      glowPhase = "on";
      glowMode = mcpSignal.mode;
      glowRisk = mcpSignal.risk;
      const inElapsed = Math.min(340, Math.max(0, nowPerf - state.glowActiveSince));
      glowFadeDelay = `-${(inElapsed / 1e3).toFixed(3)}s`;
    } else {
      if (state.glowActiveSince && state.lastGlowMeta) {
        state.glowActiveSince = 0;
        state.glowFade = {
          mode: state.lastGlowMeta.mode,
          risk: state.lastGlowMeta.risk,
          startedAt: nowPerf
        };
        clearTimeout(glowFadeTimer);
        glowFadeTimer = setTimeout(() => {
          state.glowFade = null;
          state.lastGlowMeta = null;
          glowFadeTimer = null;
          renderBottom();
        }, 1140);
      }
      if (state.glowFade) {
        const fadeElapsed = Math.max(0, nowPerf - state.glowFade.startedAt);
        if (fadeElapsed < 1120) {
          glowPhase = "fading";
          glowMode = state.glowFade.mode;
          glowRisk = state.glowFade.risk;
          glowFadeDelay = `-${(fadeElapsed / 1e3).toFixed(3)}s`;
        } else {
          state.glowFade = null;
          state.lastGlowMeta = null;
        }
      }
    }
    const shellChildren = [];
    if (glowPhase !== "off") {
      const durMs = glowMode === "pending" ? 5600 : 3400;
      const orbitDelay = `-${(nowPerf % durMs / 1e3).toFixed(3)}s`;
      const haloOrbit = el4("div", { class: "gb-bar-orbit" });
      haloOrbit.style.animationDelay = orbitDelay;
      const ringOrbit = el4("div", { class: "gb-bar-orbit" });
      ringOrbit.style.animationDelay = orbitDelay;
      const haloWrap = el4("div", { class: "gb-bar-halo", "aria-hidden": "true" }, [haloOrbit]);
      haloWrap.style.animationDelay = glowFadeDelay;
      const ringWrap = el4("div", { class: "gb-bar-ring", "aria-hidden": "true" }, [ringOrbit]);
      ringWrap.style.animationDelay = glowFadeDelay;
      if (glowPhase === "fading") {
        barNode.style.animationDelay = glowFadeDelay;
      }
      shellChildren.push(haloWrap, ringWrap);
    }
    shellChildren.push(barNode);
    const shell = el4(
      "div",
      {
        class: "gb-bar-shell",
        "data-calling": String(mcpSignal.active),
        "data-glow": glowPhase,
        "data-glow-paused": String(hasPoppedCard),
        "data-call-mode": glowMode,
        "data-risk": glowRisk
      },
      shellChildren
    );
    bottomRoot.replaceChildren(shell, particleLayer);
    if (!skipSync && islandMode && !anchor.getShuttleState().active) {
      anchor.syncAnchors(false);
    }
  }
  function cleanupTimers() {
    anchor.cleanupAnchorTimers();
    if (recentCallTimer) {
      clearTimeout(recentCallTimer);
      recentCallTimer = null;
    }
    if (recentCallFadeTimer) {
      clearTimeout(recentCallFadeTimer);
      recentCallFadeTimer = null;
    }
    clearGlowFadeTimer();
  }
  return {
    applyIslandCompactInPlace,
    setIslandExpanded,
    closeDrawerWithSmoothIsland,
    openOrToggleDrawer,
    isCurrentSessionItem,
    getLegacyRunningApproval,
    triggerRecentMcpGlow,
    getActiveMcpSignal,
    renderBottom,
    syncAnchors: anchor.syncAnchors,
    scheduleTrack: anchor.scheduleTrack,
    cancelShuttle: anchor.cancelShuttle,
    snapshotBottomRect: anchor.snapshotBottomRect,
    persistDockState: anchor.persistDockState,
    restorePaddedContainer: anchor.restorePaddedContainer,
    restoreChatClearance: anchor.restoreChatClearance,
    syncChatBottomClearance: anchor.syncChatBottomClearance,
    getCachedPill: anchor.getCachedPill,
    isExplicitComposer: anchor.isExplicitComposer,
    isShuttleActive: anchor.isShuttleActive,
    getLastIsHomeMode: anchor.getLastIsHomeMode,
    getLastPathname: anchor.getLastPathname,
    getShuttlePersistRect: anchor.getShuttlePersistRect,
    cancelTrackRaf: anchor.cancelTrackRaf,
    cleanupTimers
  };
}

// src/overlay/overlay.css
var overlay_default = '\n:host {\n  all: initial;\n  display: block;\n  width: 100%;\n  font: 13px/1.5 "Google Sans", "Inter", "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", system-ui, -apple-system, sans-serif;\n  color: var(--ink);\n  -webkit-font-smoothing: antialiased;\n}\n\n@keyframes gb-enter {\n  from {\n    opacity: 0;\n    transform: translateY(5px);\n  }\n  to {\n    opacity: 1;\n    transform: translateY(0);\n  }\n}\n\n@keyframes gb-spin {\n  to { transform: rotate(360deg); }\n}\n\n@keyframes gb-orbit {\n  from { transform: translate(-50%, -50%) rotate(0deg); }\n  to { transform: translate(-50%, -50%) rotate(360deg); }\n}\n\n.gb-root {\n  --bg: #17191f;\n  --bg-grad: linear-gradient(180deg, rgba(28, 30, 38, 0.96) 0%, rgba(20, 22, 27, 0.98) 100%);\n  --bg-deep: #101217;\n  --bg-elev: #22252e;\n  --bg-hover: #2b2f3a;\n  --border: rgba(255, 255, 255, 0.075);\n  --border-strong: rgba(255, 255, 255, 0.145);\n  --inner-highlight: inset 0 1px 0 rgba(255, 255, 255, 0.065);\n  --ink: #f1f3f8;\n  --ink-sec: #b9c0ce;\n  --ink-muted: #7f8798;\n  --cobalt: #3b71f3;\n  --cobalt-grad: linear-gradient(180deg, #4b80ff 0%, #3164e3 100%);\n  --cobalt-hover: linear-gradient(180deg, #5a8bff 0%, #3d70f0 100%);\n  --cobalt-soft: rgba(75, 128, 255, 0.14);\n  --cobalt-soft-grad: linear-gradient(155deg, rgba(75, 128, 255, 0.19) 0%, rgba(51, 103, 232, 0.08) 100%);\n  --cobalt-ink: #a4c6ff;\n  --ok: #6fd8a0;\n  --ok-soft: rgba(111, 216, 160, 0.14);\n  --warn: #f5c96e;\n  --warn-soft: rgba(245, 201, 110, 0.14);\n  --auto: #e6b76c;\n  --auto-ink: #f3d299;\n  --auto-soft: rgba(230, 183, 108, 0.12);\n  --auto-border: rgba(230, 183, 108, 0.30);\n  --auto-glow: rgba(230, 183, 108, 0.24);\n  --danger: #f48c84;\n  --danger-soft: rgba(244, 140, 132, 0.13);\n  --danger-soft-grad: linear-gradient(155deg, rgba(238, 96, 86, 0.19) 0%, rgba(217, 48, 37, 0.08) 100%);\n  --danger-solid: linear-gradient(180deg, #e5493f 0%, #c92d23 100%);\n  --code-accent: #f4cd78;\n  --diff-add-bg: rgba(111, 216, 160, 0.11);\n  --diff-add-ink: #82e3af;\n  --diff-del-bg: rgba(244, 140, 132, 0.12);\n  --diff-del-ink: #f89f97;\n  --diff-hunk-bg: rgba(138, 180, 248, 0.1);\n  --diff-hunk-ink: #a4c6ff;\n  --shadow: 0 18px 44px -12px rgba(0, 0, 0, 0.62), 0 2px 8px rgba(0, 0, 0, 0.28);\n  --shadow-bar: 0 6px 20px -8px rgba(0, 0, 0, 0.45);\n  --mono: "JetBrains Mono", "Roboto Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;\n\n  color: var(--ink);\n  width: 100%;\n  box-sizing: border-box;\n}\n\n.gb-root[data-theme="light"] {\n  --bg: #ffffff;\n  --bg-grad: linear-gradient(180deg, #ffffff 0%, #f9fafd 100%);\n  --bg-deep: #f3f6fb;\n  --bg-elev: #ebf0f8;\n  --bg-hover: #e1e8f3;\n  --border: rgba(15, 23, 42, 0.085);\n  --border-strong: rgba(15, 23, 42, 0.16);\n  --inner-highlight: inset 0 1px 0 rgba(255, 255, 255, 0.9);\n  --ink: #11141c;\n  --ink-sec: #485060;\n  --ink-muted: #727b8e;\n  --cobalt: #3367e8;\n  --cobalt-grad: linear-gradient(180deg, #4276f5 0%, #2a5cd9 100%);\n  --cobalt-hover: linear-gradient(180deg, #4f81fa 0%, #3466e5 100%);\n  --cobalt-soft: rgba(51, 103, 232, 0.1);\n  --cobalt-soft-grad: linear-gradient(155deg, rgba(51, 103, 232, 0.12) 0%, rgba(51, 103, 232, 0.04) 100%);\n  --cobalt-ink: #1f4ec7;\n  --ok: #1d7a4a;\n  --ok-soft: rgba(29, 122, 74, 0.11);\n  --warn: #9f5900;\n  --warn-soft: rgba(217, 130, 14, 0.13);\n  --auto: #9c6a18;\n  --auto-ink: #7d530e;\n  --auto-soft: rgba(168, 114, 24, 0.10);\n  --auto-border: rgba(168, 114, 24, 0.28);\n  --auto-glow: rgba(168, 114, 24, 0.18);\n  --danger: #c6352e;\n  --danger-soft: rgba(198, 53, 46, 0.1);\n  --danger-soft-grad: linear-gradient(155deg, rgba(217, 48, 37, 0.12) 0%, rgba(217, 48, 37, 0.04) 100%);\n  --danger-solid: linear-gradient(180deg, #df3f35 0%, #c1281e 100%);\n  --code-accent: #8f4f00;\n  --diff-add-bg: rgba(29, 122, 74, 0.1);\n  --diff-add-ink: #17603b;\n  --diff-del-bg: rgba(198, 53, 46, 0.1);\n  --diff-del-ink: #a5241e;\n  --diff-hunk-bg: rgba(51, 103, 232, 0.08);\n  --diff-hunk-ink: #2758d4;\n  --shadow: 0 14px 36px -10px rgba(15, 23, 42, 0.15), 0 2px 8px rgba(15, 23, 42, 0.06);\n  --shadow-bar: 0 4px 14px -6px rgba(15, 23, 42, 0.1);\n}\n\n*, *::before, *::after { box-sizing: border-box; }\nbutton, select, input { font: inherit; color: inherit; }\nbutton { cursor: pointer; }\nbutton:disabled { cursor: not-allowed; opacity: 0.42; }\n:focus-visible { outline: 2px solid var(--cobalt); outline-offset: 2px; }\n\n.gb-stack {\n  width: 100%;\n  display: flex;\n  flex-direction: column;\n  gap: 9px;\n}\n\n.gb-stack > * {\n  pointer-events: auto;\n}\n\n/* ========================================================\n * 1. 精致待审批卡（钴蓝 / 珊瑚红流光旋转光晕 + 丝滑边框）\n * ======================================================== */\n.gb-approval {\n  --orbit-dur: 5.6s;\n  --orbit-grad: conic-gradient(\n    from 0deg,\n    rgba(62, 118, 255, 0.14) 0deg,\n    rgba(62, 118, 255, 0.16) 195deg,\n    rgba(59, 113, 243, 0.56) 248deg,\n    rgba(104, 162, 255, 0.88) 286deg,\n    rgba(168, 208, 255, 0.98) 312deg,\n    rgba(68, 126, 255, 0.62) 338deg,\n    rgba(62, 118, 255, 0.14) 360deg\n  );\n  position: relative;\n  isolation: isolate;\n  border-radius: 18px;\n  padding: 1.5px;\n  box-shadow: var(--shadow);\n}\n\n.gb-approval[data-animate="true"] {\n  animation: gb-enter 160ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n\n.gb-approval[data-status="running"] {\n  --orbit-dur: 3.4s;\n}\n\n.gb-approval[data-risk="high"] {\n  --orbit-grad: conic-gradient(\n    from 0deg,\n    rgba(235, 92, 82, 0.14) 0deg,\n    rgba(235, 92, 82, 0.16) 195deg,\n    rgba(229, 73, 63, 0.58) 248deg,\n    rgba(244, 128, 118, 0.88) 286deg,\n    rgba(255, 184, 176, 0.96) 312deg,\n    rgba(235, 92, 82, 0.62) 338deg,\n    rgba(235, 92, 82, 0.14) 360deg\n  );\n}\n\n.gb-approval-halo,\n.gb-approval-ring {\n  position: absolute;\n  pointer-events: none;\n  overflow: hidden;\n}\n\n.gb-approval-halo {\n  inset: -2px;\n  border-radius: 20px;\n  filter: blur(10px);\n  opacity: 0.48;\n  z-index: -2;\n}\n\n.gb-root[data-theme="light"] .gb-approval-halo {\n  opacity: 0.34;\n}\n\n.gb-approval-ring {\n  inset: 0;\n  border-radius: 18px;\n  z-index: -1;\n}\n\n.gb-approval-orbit {\n  position: absolute;\n  left: 50%;\n  top: 50%;\n  width: 150%;\n  min-width: 960px;\n  min-height: 960px;\n  aspect-ratio: 1;\n  background: var(--orbit-grad);\n  transform: translate(-50%, -50%) rotate(0deg);\n  animation: gb-orbit var(--orbit-dur) linear infinite;\n  will-change: transform;\n}\n\n.gb-approval-body {\n  position: relative;\n  border-radius: 16.5px;\n  background: var(--bg);\n  padding: 13px 15px;\n}\n\n@media (prefers-reduced-motion: reduce) {\n  .gb-approval-orbit {\n    animation: none;\n    background: color-mix(in srgb, var(--cobalt) 42%, transparent);\n  }\n  .gb-approval[data-risk="high"] .gb-approval-orbit {\n    background: color-mix(in srgb, var(--danger) 46%, transparent);\n  }\n}\n\n.gb-apr-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 10px;\n  margin-bottom: 9px;\n}\n\n.gb-apr-title-wrap {\n  display: flex;\n  align-items: center;\n  gap: 8px;\n  min-width: 0;\n}\n\n.gb-icon-badge {\n  width: 24px;\n  height: 24px;\n  border-radius: 8px;\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  flex: none;\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n}\n.gb-icon-badge[data-tone="auto"] { background: var(--auto-soft); color: var(--auto-ink); }\n.gb-icon-badge[data-tone="danger"] { background: var(--danger-soft); color: var(--danger); }\n.gb-icon-badge[data-tone="neutral"] { background: var(--bg-elev); color: var(--ink-sec); }\n\n.gb-apr-title {\n  margin: 0;\n  font-size: 13.5px;\n  font-weight: 560;\n  letter-spacing: -0.01em;\n  color: var(--ink);\n  min-width: 0;\n}\n\n.gb-apr-right {\n  display: flex;\n  align-items: center;\n  gap: 3px;\n  flex: none;\n}\n\n.gb-pager {\n  display: inline-flex;\n  align-items: center;\n  gap: 2px;\n  padding: 1px 4px;\n  border-radius: 999px;\n  background: var(--bg-elev);\n  border: 1px solid var(--border);\n  margin-right: 2px;\n}\n\n.gb-pager-num {\n  font-size: 11px;\n  font-variant-numeric: tabular-nums;\n  color: var(--ink-sec);\n  padding: 0 2px;\n}\n\n.gb-mini-btn {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  width: 24px;\n  height: 24px;\n  padding: 0;\n  border: 0;\n  border-radius: 999px;\n  background: transparent;\n  color: var(--ink-muted);\n  transition: background-color 0.14s ease, color 0.14s ease;\n}\n.gb-mini-btn:hover:not(:disabled) { background: var(--bg-elev); color: var(--ink); }\n\n.gb-chip {\n  display: inline-flex;\n  align-items: center;\n  gap: 5px;\n  padding: 2px 8px;\n  border-radius: 999px;\n  font-size: 11px;\n  font-weight: 560;\n  background: var(--bg-elev);\n  color: var(--ink-sec);\n  white-space: nowrap;\n}\n.gb-chip[data-tone="cobalt"] { background: var(--cobalt-soft); color: var(--cobalt-ink); }\n.gb-chip[data-tone="ok"] { background: var(--ok-soft); color: var(--ok); }\n.gb-chip[data-tone="warn"] { background: var(--warn-soft); color: var(--warn); }\n.gb-chip[data-tone="auto"] { background: var(--auto-soft); color: var(--auto-ink); }\n.gb-chip[data-tone="danger"] { background: var(--danger-soft); color: var(--danger); }\n\n.gb-chip-dot {\n  width: 5px;\n  height: 5px;\n  border-radius: 50%;\n  background: currentColor;\n  flex: none;\n}\n\n.gb-cmd-box {\n  position: relative;\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-left: 2.5px solid color-mix(in srgb, var(--cobalt) 70%, transparent);\n  border-radius: 11px;\n  padding: 8px 12px;\n  margin-bottom: 10px;\n}\n.gb-approval[data-risk="high"] .gb-cmd-box {\n  border-left-color: color-mix(in srgb, var(--danger) 75%, transparent);\n}\n\n.gb-cmd-path {\n  font-family: var(--mono);\n  font-size: 12px;\n  font-weight: 500;\n  color: var(--code-accent);\n  overflow-wrap: anywhere;\n  line-height: 1.45;\n}\n\n.gb-cmd-code {\n  display: flex;\n  align-items: baseline;\n  gap: 7px;\n  font-family: var(--mono);\n  font-size: 12.5px;\n  font-weight: 520;\n  color: var(--ink);\n  overflow-wrap: anywhere;\n  white-space: pre-wrap;\n  line-height: 1.5;\n}\n.gb-cmd-prompt {\n  color: var(--cobalt-ink);\n  font-weight: 650;\n  user-select: none;\n  flex: none;\n}\n.gb-approval[data-risk="high"] .gb-cmd-prompt {\n  color: var(--danger);\n}\n.gb-cmd-cwd {\n  margin-top: 4px;\n  font-family: var(--mono);\n  font-size: 11px;\n  color: var(--ink-muted);\n  overflow-wrap: anywhere;\n}\n\n.gb-cmd-impact {\n  margin: 4px 0 0;\n  font-size: 12px;\n  color: var(--ink-sec);\n  line-height: 1.45;\n  overflow-wrap: anywhere;\n}\n\n.gb-diff-box {\n  margin-bottom: 10px;\n  border-radius: 11px;\n  overflow: hidden;\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n}\n\n.gb-diff-pre {\n  margin: 0;\n  padding: 7px 0;\n  max-height: 164px;\n  overflow: auto;\n  font-family: var(--mono);\n  font-size: 11px;\n  line-height: 1.5;\n  tab-size: 2;\n  scrollbar-width: thin;\n}\n\n.gb-diff-line { display: block; padding: 0 11px; white-space: pre; }\n.gb-diff-line[data-kind="add"] { background: var(--diff-add-bg); color: var(--diff-add-ink); }\n.gb-diff-line[data-kind="del"] { background: var(--diff-del-bg); color: var(--diff-del-ink); }\n.gb-diff-line[data-kind="hunk"] { background: var(--diff-hunk-bg); color: var(--diff-hunk-ink); }\n\n.gb-apr-foot {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  flex-wrap: wrap;\n}\n\n.gb-apr-left {\n  display: flex;\n  align-items: center;\n  gap: 8px;\n  flex-wrap: wrap;\n}\n\n.gb-apr-actions {\n  display: flex;\n  align-items: center;\n  gap: 7px;\n  margin-left: auto;\n}\n\n.gb-chev {\n  transition: transform 0.16s ease;\n  flex: none;\n}\n.gb-chev[data-open="true"] { transform: rotate(90deg); }\n\n.gb-link-btn {\n  display: inline-flex;\n  align-items: center;\n  gap: 4px;\n  height: 28px;\n  padding: 0 10px;\n  border: 1px solid var(--border);\n  border-radius: 999px;\n  background: rgba(255, 255, 255, 0.02);\n  color: var(--ink-sec);\n  font-size: 11.5px;\n  font-weight: 500;\n  transition: background-color 0.14s ease, border-color 0.14s ease, color 0.14s ease;\n}\n.gb-link-btn:hover { background: var(--bg-elev); border-color: var(--border-strong); color: var(--ink); }\n\n.gb-btn-primary,\n.gb-btn-tonal,\n.gb-btn-danger,\n.gb-btn-danger-solid,\n.gb-btn-ghost {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  gap: 5px;\n  height: 30px;\n  border-radius: 999px;\n  font-size: 12.5px;\n  line-height: 1;\n  transition: transform 0.1s ease, filter 0.15s ease, background-color 0.15s ease, border-color 0.15s ease, box-shadow 0.15s ease;\n}\n.gb-btn-primary:active:not(:disabled),\n.gb-btn-tonal:active:not(:disabled),\n.gb-btn-danger:active:not(:disabled),\n.gb-btn-danger-solid:active:not(:disabled) {\n  transform: scale(0.975);\n}\n\n.gb-btn-primary {\n  padding: 0 16px;\n  border: 0;\n  background: var(--cobalt-grad);\n  color: #ffffff;\n  font-weight: 580;\n  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.22), 0 4px 12px -4px rgba(51, 103, 232, 0.55);\n}\n.gb-btn-primary:hover:not(:disabled) {\n  background: var(--cobalt-hover);\n  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.28), 0 6px 16px -4px rgba(51, 103, 232, 0.65);\n}\n\n.gb-btn-tonal {\n  padding: 0 14px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  color: var(--ink);\n  font-weight: 520;\n}\n.gb-btn-tonal:hover:not(:disabled) { background: var(--bg-hover); border-color: rgba(255, 255, 255, 0.22); }\n\n/* 极简分裂放行按钮：左半直接放行，右半小箭头切换「允许同类」↔「允许所有命令」 */\n.gb-split-wrap {\n  position: relative;\n  display: inline-flex;\n  align-items: center;\n}\n.gb-split-btn {\n  display: inline-flex;\n  align-items: stretch;\n  height: 30px;\n  border-radius: 999px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  overflow: hidden;\n  transition: border-color 0.15s ease, background-color 0.15s ease;\n}\n.gb-split-btn:hover {\n  border-color: rgba(255, 255, 255, 0.24);\n}\n.gb-root[data-theme="light"] .gb-split-btn:hover {\n  border-color: rgba(18, 22, 31, 0.24);\n}\n.gb-split-main,\n.gb-split-caret {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  border: 0;\n  background: transparent;\n  color: var(--ink);\n  font-size: 12.5px;\n  line-height: 1;\n  transition: background-color 0.14s ease, color 0.14s ease;\n}\n.gb-split-main {\n  padding: 0 10px 0 13px;\n  font-weight: 520;\n  white-space: nowrap;\n}\n.gb-split-caret {\n  width: 26px;\n  padding: 0 2px 0 0;\n  border-left: 1px solid var(--border);\n  color: var(--ink-sec);\n}\n.gb-split-main:hover:not(:disabled),\n.gb-split-caret:hover:not(:disabled),\n.gb-split-caret[aria-expanded="true"] {\n  background: var(--bg-hover);\n  color: var(--ink);\n}\n.gb-split-caret svg {\n  transition: transform 0.16s ease;\n  transform: rotate(90deg);\n}\n.gb-split-caret[aria-expanded="true"] svg {\n  transform: rotate(-90deg);\n}\n.gb-split-menu {\n  position: absolute;\n  bottom: calc(100% + 7px);\n  right: 0;\n  min-width: 204px;\n  padding: 5px;\n  border-radius: 13px;\n  background: var(--bg);\n  border: 1px solid var(--border-strong);\n  box-shadow: 0 14px 32px rgba(0, 0, 0, 0.44), 0 0 0 1px rgba(255, 255, 255, 0.04);\n  display: flex;\n  flex-direction: column;\n  gap: 2px;\n  z-index: 40;\n  animation: gb-enter 0.14s ease both;\n}\n.gb-root[data-theme="light"] .gb-split-menu {\n  box-shadow: 0 12px 28px rgba(18, 22, 31, 0.16);\n}\n.gb-split-opt {\n  display: flex;\n  align-items: flex-start;\n  justify-content: space-between;\n  gap: 10px;\n  width: 100%;\n  padding: 7px 9px;\n  border: 0;\n  border-radius: 9px;\n  background: transparent;\n  color: var(--ink);\n  text-align: left;\n  transition: background-color 0.12s ease;\n}\n.gb-split-opt:hover {\n  background: var(--bg-elev);\n}\n.gb-split-opt[aria-checked="true"] {\n  background: var(--cobalt-soft);\n}\n.gb-split-opt-body {\n  display: flex;\n  flex-direction: column;\n  gap: 2px;\n  min-width: 0;\n}\n.gb-split-opt-title {\n  font-size: 12px;\n  font-weight: 560;\n  color: var(--ink);\n}\n.gb-split-opt[aria-checked="true"] .gb-split-opt-title {\n  color: var(--cobalt-ink);\n}\n.gb-split-opt-hint {\n  font-size: 10.5px;\n  color: var(--ink-muted);\n  line-height: 1.35;\n}\n.gb-split-check {\n  font-size: 11px;\n  color: var(--cobalt-ink);\n  font-weight: 650;\n  padding-top: 1px;\n  flex: none;\n}\n\n/* 设置抽屉内已放行同类命令前缀小标签 */\n.gb-prefix-bar {\n  display: flex;\n  align-items: center;\n  flex-wrap: wrap;\n  gap: 5px;\n  padding: 2px 0 6px;\n}\n.gb-prefix-label {\n  font-size: 11px;\n  color: var(--ink-muted);\n}\n.gb-prefix-chip {\n  display: inline-flex;\n  align-items: center;\n  gap: 4px;\n  padding: 2px 7px 2px 8px;\n  border-radius: 999px;\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n  font-family: var(--mono);\n  font-size: 11px;\n  line-height: 1.3;\n}\n.gb-prefix-del {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  width: 14px;\n  height: 14px;\n  padding: 0;\n  border: 0;\n  border-radius: 50%;\n  background: transparent;\n  color: inherit;\n  font-size: 12px;\n  line-height: 1;\n  opacity: 0.72;\n}\n.gb-prefix-del:hover:not(:disabled) {\n  opacity: 1;\n  background: rgba(255, 255, 255, 0.14);\n}\n\n.gb-btn-danger {\n  padding: 0 14px;\n  border: 1px solid color-mix(in srgb, var(--danger) 24%, transparent);\n  background: var(--danger-soft);\n  color: var(--danger);\n  font-weight: 560;\n}\n.gb-btn-danger:hover:not(:disabled) {\n  background: color-mix(in srgb, var(--danger) 22%, transparent);\n  border-color: color-mix(in srgb, var(--danger) 42%, transparent);\n}\n\n.gb-btn-danger-solid {\n  padding: 0 18px;\n  border: 0;\n  background: var(--danger-solid);\n  color: #ffffff;\n  font-weight: 580;\n  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.2), 0 4px 14px -4px rgba(217, 48, 37, 0.55);\n}\n.gb-btn-danger-solid:hover:not(:disabled) { filter: brightness(1.08); }\n.gb-btn-danger-solid:disabled { box-shadow: none; }\n\n.gb-btn-ghost {\n  padding: 0 12px;\n  border: 0;\n  background: transparent;\n  color: var(--ink-muted);\n  font-size: 12px;\n  font-weight: 500;\n}\n.gb-btn-ghost:hover:not(:disabled) { background: var(--bg-elev); color: var(--ink); }\n\n.gb-running-inline {\n  display: inline-flex;\n  align-items: center;\n  gap: 8px;\n  height: 30px;\n  padding: 0 4px;\n  color: var(--ink-sec);\n  font-size: 12.5px;\n  font-weight: 500;\n}\n\n.gb-spinner {\n  width: 14px;\n  height: 14px;\n  border-radius: 50%;\n  border: 1.75px solid var(--border-strong);\n  border-top-color: var(--ink);\n  animation: gb-spin 0.78s linear infinite;\n  flex: none;\n}\n\n@media (prefers-reduced-motion: reduce) {\n  .gb-spinner { animation: none; }\n}\n\n/* ========================================================\n * 2. 轻量弹出抽屉（权限设置 / 最近记录）+ 统一勾选确认框\n * ======================================================== */\n.gb-drawer {\n  background: var(--bg);\n  border: 1px solid var(--border-strong);\n  border-radius: 18px;\n  box-shadow:\n    0 0 26px -8px rgba(75, 128, 255, 0.18),\n    var(--shadow);\n  overflow: visible;\n  display: flex;\n  flex-direction: column;\n  max-height: var(--gb-top-max-h, 468px);\n}\n\n.gb-drawer[data-animate="true"] {\n  animation: gb-enter 160ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n\n.gb-drawer-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 10px;\n  padding: 10px 14px 10px 15px;\n  border-bottom: 1px solid var(--border);\n}\n\n.gb-drawer-title {\n  font-size: 13px;\n  font-weight: 580;\n  letter-spacing: -0.01em;\n  color: var(--ink);\n  display: flex;\n  align-items: center;\n  gap: 8px;\n}\n\n.gb-drawer-body {\n  padding: 14px 15px;\n  overflow: auto;\n  scrollbar-width: thin;\n}\n\n.gb-select-wrap {\n  position: relative;\n  display: inline-flex;\n  align-items: center;\n}\n\n.gb-proj-trigger {\n  display: inline-flex;\n  align-items: center;\n  gap: 5px;\n  height: 24px;\n  padding: 0 9px 0 10px;\n  border-radius: 999px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  color: var(--ink);\n  font-size: 11.5px;\n  font-weight: 560;\n  transition: background-color 0.14s ease, border-color 0.14s ease;\n}\n.gb-proj-trigger:hover { background: var(--bg-hover); }\n.gb-proj-trigger[data-accent="cobalt"] {\n  background: var(--cobalt-soft);\n  border-color: color-mix(in srgb, var(--cobalt) 42%, var(--border));\n  color: var(--cobalt-ink);\n}\n.gb-proj-trigger[data-accent="cobalt"]:hover {\n  background: color-mix(in srgb, var(--cobalt) 22%, transparent);\n}\n\n.gb-proj-menu {\n  position: absolute;\n  top: calc(100% + 6px);\n  left: 0;\n  min-width: 212px;\n  max-width: 300px;\n  padding: 4px;\n  border-radius: 12px;\n  background: var(--bg);\n  border: 1px solid var(--border-strong);\n  box-shadow: var(--inner-highlight), var(--shadow);\n  z-index: 40;\n  display: flex;\n  flex-direction: column;\n  gap: 2px;\n  animation: gb-enter 120ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n\n.gb-proj-row {\n  display: flex;\n  align-items: center;\n  gap: 4px;\n  width: 100%;\n}\n\n.gb-proj-row > .gb-proj-item {\n  flex: 1;\n  min-width: 0;\n}\n\n.gb-proj-del-btn {\n  flex: none;\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  width: 24px;\n  height: 24px;\n  padding: 0;\n  border: 0;\n  border-radius: 7px;\n  background: transparent;\n  color: var(--ink-muted);\n  opacity: 0.68;\n  transition: background-color 0.12s ease, color 0.12s ease, opacity 0.12s ease;\n}\n.gb-proj-row:hover .gb-proj-del-btn,\n.gb-proj-del-btn:focus-visible {\n  opacity: 1;\n}\n.gb-proj-del-btn:hover:not(:disabled) {\n  background: var(--danger-soft);\n  color: var(--danger);\n  opacity: 1;\n}\n.gb-proj-del-btn:disabled {\n  opacity: 0.38;\n  cursor: wait;\n}\n\n.gb-proj-confirm-row {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 6px;\n  width: 100%;\n  padding: 5px 8px;\n  border-radius: 8px;\n  background: var(--danger-soft);\n  border: 1px solid color-mix(in srgb, var(--danger) 28%, transparent);\n}\n.gb-proj-confirm-text {\n  min-width: 0;\n  overflow: hidden;\n  text-overflow: ellipsis;\n  white-space: nowrap;\n  font-size: 11px;\n  font-weight: 560;\n  color: var(--danger);\n}\n.gb-proj-confirm-acts {\n  display: inline-flex;\n  align-items: center;\n  gap: 4px;\n  flex: none;\n}\n.gb-proj-confirm-ok,\n.gb-proj-confirm-cancel {\n  height: 22px;\n  padding: 0 7px;\n  border-radius: 6px;\n  font-size: 11px;\n  font-weight: 560;\n  line-height: 1;\n}\n.gb-proj-confirm-ok {\n  border: 0;\n  background: var(--danger-solid);\n  color: #fff;\n}\n.gb-proj-confirm-ok:hover:not(:disabled) { filter: brightness(1.08); }\n.gb-proj-confirm-ok:disabled { opacity: 0.55; cursor: wait; }\n.gb-proj-confirm-cancel {\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  color: var(--ink-sec);\n}\n.gb-proj-confirm-cancel:hover:not(:disabled) {\n  background: var(--bg-hover);\n  color: var(--ink);\n}\n\n.gb-proj-item {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  width: 100%;\n  padding: 6px 10px;\n  border: 0;\n  border-radius: 8px;\n  background: transparent;\n  color: var(--ink-sec);\n  font-size: 12px;\n  font-weight: 500;\n  text-align: left;\n  transition: background-color 0.12s ease, color 0.12s ease;\n}\n.gb-proj-item:hover { background: var(--bg-elev); color: var(--ink); }\n.gb-proj-item[aria-selected="true"] {\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n  font-weight: 580;\n}\n.gb-proj-item-main {\n  display: inline-flex;\n  align-items: center;\n  gap: 6px;\n  min-width: 0;\n  overflow: hidden;\n}\n.gb-proj-item-name {\n  overflow: hidden;\n  text-overflow: ellipsis;\n  white-space: nowrap;\n}\n.gb-proj-default {\n  flex: none;\n  padding: 1px 5px;\n  border-radius: 999px;\n  background: var(--bg-elev);\n  border: 1px solid var(--border);\n  font-size: 10px;\n  font-weight: 550;\n  color: var(--ink-muted);\n}\n.gb-proj-sep {\n  height: 1px;\n  margin: 3px 6px;\n  background: var(--border);\n}\n.gb-proj-add {\n  color: var(--cobalt-ink);\n  font-weight: 560;\n  justify-content: flex-start;\n  gap: 6px;\n}\n.gb-proj-add:hover {\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n}\n\n.gb-select {\n  padding: 4px 10px;\n  border-radius: 999px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  color: var(--ink);\n  font-size: 11.5px;\n  font-weight: 550;\n  cursor: pointer;\n}\n.gb-select option { background: var(--bg); color: var(--ink); }\n\n.gb-mode-grid {\n  display: grid;\n  grid-template-columns: repeat(2, minmax(0, 1fr));\n  gap: 10px;\n  margin-bottom: 10px;\n}\n@media (max-width: 520px) {\n  .gb-mode-grid { grid-template-columns: 1fr; }\n}\n\n.gb-mode-card {\n  display: flex;\n  flex-direction: column;\n  align-items: flex-start;\n  gap: 6px;\n  padding: 12px 13px;\n  border-radius: 14px;\n  border: 1px solid var(--border);\n  background: var(--bg-deep);\n  text-align: left;\n  transition: border-color 0.16s ease, background-color 0.16s ease, transform 0.14s ease, box-shadow 0.16s ease;\n}\n.gb-mode-card:hover:not(:disabled) {\n  background: var(--bg-elev);\n  border-color: var(--border-strong);\n  transform: translateY(-1px);\n}\n.gb-mode-card[aria-checked="true"] {\n  background: var(--cobalt-soft);\n  border-color: color-mix(in srgb, var(--cobalt) 52%, transparent);\n  box-shadow: 0 0 18px -6px rgba(59, 113, 243, 0.34);\n}\n.gb-mode-card[data-auto="true"][aria-checked="true"] {\n  background: var(--auto-soft);\n  border-color: color-mix(in srgb, var(--auto) 48%, transparent);\n  box-shadow: 0 0 18px -6px var(--auto-glow);\n}\n.gb-mode-card[data-danger="true"][aria-checked="true"] {\n  background: var(--danger-soft);\n  border-color: color-mix(in srgb, var(--danger) 50%, transparent);\n  box-shadow: 0 0 18px -6px rgba(229, 73, 63, 0.32);\n}\n\n.gb-mode-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  width: 100%;\n}\n\n.gb-mode-title {\n  display: inline-flex;\n  align-items: center;\n  gap: 7px;\n  font-size: 13px;\n  font-weight: 580;\n  color: var(--ink);\n}\n.gb-mode-desc {\n  font-size: 11.5px;\n  color: var(--ink-muted);\n  line-height: 1.48;\n}\n.gb-mode-card[aria-checked="true"] .gb-mode-desc { color: var(--ink-sec); }\n\n.gb-custom-summary {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  padding: 8px 12px;\n  margin-bottom: 10px;\n  border-radius: 11px;\n  background: var(--bg-deep);\n  border: 1px solid var(--border-strong);\n  font-size: 12px;\n  color: var(--ink-sec);\n  line-height: 1.45;\n}\n.gb-custom-summary[data-elevated="true"] {\n  background: var(--auto-soft);\n  border-color: var(--auto-border);\n  color: var(--auto-ink);\n}\n\n/* 摘要区单行开关：自动跳过网页权限确认 */\n.gb-switch-row {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 12px;\n  padding: 10px 13px;\n  margin-bottom: 10px;\n  border-radius: 13px;\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  transition: border-color 0.15s ease;\n}\n.gb-switch-row[data-on="true"] {\n  border-color: color-mix(in srgb, var(--cobalt) 36%, var(--border));\n}\n\n.gb-switch-left {\n  display: flex;\n  align-items: center;\n  gap: 10px;\n  min-width: 0;\n}\n\n.gb-switch-info { min-width: 0; }\n.gb-switch-title { font-size: 12.5px; font-weight: 540; color: var(--ink); }\n\n.gb-risk-tip {\n  padding: 10px 12px;\n  border-radius: 11px;\n  background: color-mix(in srgb, var(--cobalt) 10%, var(--bg-elev));\n  border: 1px solid color-mix(in srgb, var(--cobalt) 22%, var(--border));\n  color: var(--ink);\n  font-size: 12px;\n  line-height: 1.55;\n}\n.gb-risk-tip strong {\n  display: block;\n  margin-bottom: 3px;\n  font-size: 12px;\n  font-weight: 600;\n  color: var(--cobalt-ink);\n}\n.gb-risk-tip p {\n  margin: 0;\n  color: var(--ink);\n}\n\n.gb-risk-warning {\n  display: flex;\n  flex-direction: column;\n  gap: 4px;\n  font-size: 12px;\n  line-height: 1.6;\n  color: var(--ink-muted);\n}\n.gb-risk-warning strong {\n  display: block;\n  font-size: 12px;\n  font-weight: 600;\n  color: var(--danger);\n}\n.gb-risk-warning p {\n  margin: 0;\n}\n.gb-risk-warning a {\n  color: var(--cobalt-ink);\n  font-weight: 500;\n  text-decoration: none;\n  white-space: nowrap;\n}\n.gb-risk-warning a:hover {\n  text-decoration: underline;\n}\n\n.gb-toggle-pill {\n  position: relative;\n  width: 40px;\n  height: 22px;\n  flex: none;\n  border-radius: 999px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  padding: 0;\n  transition: background-color 0.18s ease, border-color 0.18s ease, box-shadow 0.18s ease;\n}\n.gb-toggle-pill::after {\n  content: "";\n  position: absolute;\n  top: 2px;\n  left: 2px;\n  width: 16px;\n  height: 16px;\n  border-radius: 50%;\n  background: var(--ink-muted);\n  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.35);\n  transition: transform 0.2s cubic-bezier(0.22, 1, 0.36, 1), background-color 0.18s ease;\n}\n.gb-toggle-pill[aria-checked="true"] {\n  background: var(--cobalt-grad);\n  border-color: transparent;\n  box-shadow: 0 0 0 3px color-mix(in srgb, var(--cobalt) 18%, transparent);\n}\n.gb-toggle-pill[aria-checked="true"]::after {\n  transform: translateX(18px);\n  background: #ffffff;\n}\n\n/* 统一风险勾选确认盒（精致暗黑自定义复选框 + 均匀柔红光晕，未勾选不可点确认） */\n.gb-risk-confirm {\n  background: var(--bg-deep);\n  border: 1px solid color-mix(in srgb, var(--danger) 44%, var(--border));\n  border-radius: 14px;\n  padding: 15px 16px;\n  box-shadow: 0 0 22px -6px rgba(229, 73, 63, 0.24);\n  display: flex;\n  flex-direction: column;\n  gap: 12px;\n  animation: gb-enter 150ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n\n.gb-risk-head {\n  display: flex;\n  align-items: center;\n  gap: 9px;\n}\n\n.gb-risk-title {\n  margin: 0;\n  font-size: 13.5px;\n  font-weight: 600;\n  letter-spacing: -0.01em;\n  color: var(--danger);\n}\n\n.gb-risk-msg {\n  margin: 0;\n  font-size: 13px;\n  color: var(--ink);\n  line-height: 1.58;\n}\n\n.gb-risk-check {\n  display: flex;\n  align-items: center;\n  gap: 10px;\n  padding: 10px 12px;\n  border-radius: 11px;\n  background: var(--bg);\n  border: 1px solid var(--border);\n  font-size: 12.5px;\n  color: var(--ink-sec);\n  cursor: pointer;\n  user-select: none;\n  transition: border-color 0.15s ease, background-color 0.15s ease, color 0.15s ease;\n}\n.gb-risk-check:hover {\n  border-color: var(--border-strong);\n  color: var(--ink);\n}\n.gb-risk-check[data-checked="true"] {\n  border-color: color-mix(in srgb, var(--danger) 48%, transparent);\n  background: color-mix(in srgb, var(--danger) 8%, var(--bg));\n  color: var(--ink);\n}\n\n.gb-risk-check input[type="checkbox"] {\n  appearance: none;\n  -webkit-appearance: none;\n  position: relative;\n  width: 17px;\n  height: 17px;\n  margin: 0;\n  flex: none;\n  border-radius: 5px;\n  border: 1.5px solid var(--border-strong);\n  background: var(--bg-deep);\n  cursor: pointer;\n  transition: background-color 0.14s ease, border-color 0.14s ease, box-shadow 0.14s ease;\n}\n.gb-risk-check:hover input[type="checkbox"] {\n  border-color: color-mix(in srgb, var(--danger) 65%, var(--border-strong));\n}\n.gb-risk-check input[type="checkbox"]:checked {\n  border-color: #df3f35;\n  background: #df3f35;\n  box-shadow: 0 0 0 3px rgba(223, 63, 53, 0.2);\n}\n.gb-risk-check input[type="checkbox"]:checked::after {\n  content: "";\n  position: absolute;\n  left: 5px;\n  top: 2px;\n  width: 4.5px;\n  height: 8.5px;\n  border: solid #ffffff;\n  border-width: 0 2px 2px 0;\n  transform: rotate(42deg);\n}\n\n.gb-risk-foot {\n  display: flex;\n  align-items: center;\n  justify-content: flex-end;\n  gap: 8px;\n}\n\n/* 添加工作区表单 & 空状态卡片 */\n.gb-empty-box {\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-radius: 14px;\n  padding: 18px 16px;\n  display: flex;\n  flex-direction: column;\n  align-items: flex-start;\n  gap: 8px;\n}\n.gb-empty-title {\n  font-size: 13.5px;\n  font-weight: 600;\n  color: var(--ink);\n}\n.gb-empty-sub {\n  margin: 0 0 4px;\n  font-size: 12px;\n  color: var(--ink-muted);\n  line-height: 1.55;\n}\n\n.gb-ws-box {\n  background: var(--bg-deep);\n  border: 1px solid color-mix(in srgb, var(--cobalt) 36%, var(--border));\n  border-radius: 14px;\n  padding: 15px 16px;\n  display: flex;\n  flex-direction: column;\n  gap: 11px;\n  animation: gb-enter 150ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n.gb-ws-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n}\n.gb-ws-head-main {\n  display: flex;\n  align-items: center;\n  gap: 9px;\n}\n.gb-ws-title {\n  margin: 0;\n  font-size: 13.5px;\n  font-weight: 600;\n  letter-spacing: -0.01em;\n  color: var(--ink);\n}\n.gb-ws-hint {\n  margin: 0;\n  font-size: 11.5px;\n  color: var(--ink-muted);\n  line-height: 1.48;\n}\n.gb-ws-field {\n  display: flex;\n  flex-direction: column;\n  gap: 5px;\n}\n.gb-ws-label {\n  font-size: 11.5px;\n  font-weight: 560;\n  color: var(--ink-sec);\n}\n.gb-ws-input {\n  width: 100%;\n  box-sizing: border-box;\n  height: 34px;\n  padding: 0 11px;\n  border-radius: 9px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg);\n  color: var(--ink);\n  font: 12.5px/1.4 var(--mono);\n  outline: none;\n  transition: border-color 0.14s ease, box-shadow 0.14s ease;\n}\n.gb-ws-input::placeholder {\n  color: var(--ink-muted);\n  font-family: inherit;\n}\n.gb-ws-input:focus {\n  border-color: var(--cobalt);\n  box-shadow: 0 0 0 3px var(--cobalt-soft);\n}\n.gb-ws-input:disabled {\n  opacity: 0.6;\n  cursor: not-allowed;\n}\n.gb-ws-check {\n  display: flex;\n  align-items: center;\n  gap: 9px;\n  padding: 8px 11px;\n  border-radius: 10px;\n  background: var(--bg);\n  border: 1px solid var(--border);\n  font-size: 12px;\n  color: var(--ink-sec);\n  cursor: pointer;\n  user-select: none;\n  transition: border-color 0.14s ease, background-color 0.14s ease, color 0.14s ease;\n}\n.gb-ws-check:hover {\n  border-color: var(--border-strong);\n  color: var(--ink);\n}\n.gb-ws-check[data-checked="true"] {\n  border-color: color-mix(in srgb, var(--cobalt) 46%, transparent);\n  background: color-mix(in srgb, var(--cobalt) 8%, var(--bg));\n  color: var(--ink);\n}\n.gb-ws-check input[type="checkbox"] {\n  appearance: none;\n  -webkit-appearance: none;\n  position: relative;\n  width: 16px;\n  height: 16px;\n  margin: 0;\n  flex: none;\n  border-radius: 5px;\n  border: 1.5px solid var(--border-strong);\n  background: var(--bg-deep);\n  cursor: pointer;\n  transition: background-color 0.14s ease, border-color 0.14s ease, box-shadow 0.14s ease;\n}\n.gb-ws-check input[type="checkbox"]:checked {\n  border-color: var(--cobalt);\n  background: var(--cobalt);\n  box-shadow: 0 0 0 3px var(--cobalt-soft);\n}\n.gb-ws-check input[type="checkbox"]:checked::after {\n  content: "";\n  position: absolute;\n  left: 4.5px;\n  top: 1.5px;\n  width: 4px;\n  height: 8px;\n  border: solid #ffffff;\n  border-width: 0 2px 2px 0;\n  transform: rotate(42deg);\n}\n.gb-ws-error {\n  padding: 8px 10px;\n  border-radius: 9px;\n  background: var(--danger-soft);\n  border: 1px solid color-mix(in srgb, var(--danger) 35%, transparent);\n  color: var(--danger);\n  font-size: 12px;\n  line-height: 1.48;\n}\n.gb-ws-foot {\n  display: flex;\n  align-items: center;\n  justify-content: flex-end;\n  gap: 8px;\n}\n\n.gb-more-toggle {\n  display: inline-flex;\n  align-items: center;\n  gap: 5px;\n  padding: 4px 8px 4px 4px;\n  border: 0;\n  border-radius: 999px;\n  background: transparent;\n  color: var(--ink-muted);\n  font-size: 12px;\n  font-weight: 500;\n  transition: color 0.14s ease, background-color 0.14s ease;\n}\n.gb-more-toggle:hover { color: var(--ink); background: var(--bg-elev); }\n\n.gb-advanced-wrap {\n  margin-top: 10px;\n  padding-top: 11px;\n  border-top: 1px solid var(--border);\n  display: flex;\n  flex-direction: column;\n  gap: 10px;\n}\n\n.gb-perm-cols {\n  display: grid;\n  grid-template-columns: repeat(2, minmax(0, 1fr));\n  gap: 10px;\n}\n@media (max-width: 620px) {\n  .gb-perm-cols { grid-template-columns: 1fr; }\n}\n\n.gb-box {\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-radius: 13px;\n  padding: 11px 13px;\n}\n.gb-box-danger { border-color: color-mix(in srgb, var(--danger) 30%, var(--border)); }\n\n.gb-box-title {\n  margin: 0 0 8px;\n  font-size: 11.5px;\n  font-weight: 600;\n  color: var(--ink-muted);\n}\n.gb-box-danger .gb-box-title { color: var(--danger); }\n\n.gb-prow {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  padding: 6px 0;\n}\n.gb-prow + .gb-prow { border-top: 1px solid var(--border); }\n.gb-prow-info { min-width: 0; }\n.gb-prow-name { font-size: 12.5px; font-weight: 520; color: var(--ink); }\n.gb-prow-sub { font-size: 11px; color: var(--ink-muted); line-height: 1.35; }\n.gb-prow-sub.warn { color: var(--danger); }\n\n.gb-tri {\n  display: inline-grid;\n  grid-template-columns: repeat(3, 1fr);\n  gap: 2px;\n  padding: 2px;\n  border-radius: 999px;\n  background: var(--bg);\n  border: 1px solid var(--border);\n  flex: none;\n}\n\n.gb-tri-btn {\n  padding: 3px 8px;\n  border: 0;\n  border-radius: 999px;\n  background: transparent;\n  color: var(--ink-muted);\n  font-size: 11px;\n  font-weight: 500;\n  transition: background-color 0.14s ease, color 0.14s ease;\n}\n.gb-tri-btn:hover:not(:disabled) { color: var(--ink); }\n.gb-tri-btn[aria-checked="true"][data-v="allow"] { background: var(--ok-soft); color: var(--ok); font-weight: 600; }\n.gb-tri-btn[aria-checked="true"][data-v="ask"] { background: var(--cobalt-soft); color: var(--cobalt-ink); font-weight: 600; }\n.gb-tri-btn[aria-checked="true"][data-v="deny"] { background: var(--danger-soft); color: var(--danger); font-weight: 600; }\n\n.gb-perm-foot {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 10px;\n  flex-wrap: wrap;\n}\n\n.gb-list-row {\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-radius: 12px;\n  padding: 10px 12px;\n  margin-bottom: 8px;\n}\n.gb-list-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  margin-bottom: 3px;\n}\n.gb-log-details { margin-top: 6px; padding-top: 6px; border-top: 1px solid var(--border); }\n.gb-log-details summary { cursor: pointer; font-size: 11.5px; color: var(--cobalt-ink); }\n.gb-log-pre {\n  margin: 6px 0 0;\n  padding: 7px 9px;\n  border-radius: 9px;\n  background: var(--bg);\n  border: 1px solid var(--border);\n  font-family: var(--mono);\n  font-size: 11px;\n  max-height: 130px;\n  overflow: auto;\n  white-space: pre-wrap;\n  overflow-wrap: anywhere;\n}\n\n.gb-empty {\n  text-align: center;\n  padding: 20px 12px;\n  color: var(--ink-muted);\n  font-size: 12.5px;\n}\n\n/* ========================================================\n * 3. 输入框下方精致浮岛单行控制条 + 同款旋转流光光晕（调用 MCP 时亮起）\n * ======================================================== */\n.gb-bar-shell {\n  --bar-orbit-dur: 3.4s;\n  --bar-orbit-grad: conic-gradient(\n    from 0deg,\n    rgba(62, 118, 255, 0.14) 0deg,\n    rgba(62, 118, 255, 0.16) 195deg,\n    rgba(59, 113, 243, 0.56) 248deg,\n    rgba(104, 162, 255, 0.88) 286deg,\n    rgba(168, 208, 255, 0.98) 312deg,\n    rgba(68, 126, 255, 0.62) 338deg,\n    rgba(62, 118, 255, 0.14) 360deg\n  );\n  position: relative;\n  isolation: isolate;\n  width: 100%;\n  border-radius: 999px;\n  padding: 1.5px;\n}\n\n.gb-bar-shell[data-call-mode="pending"] {\n  --bar-orbit-dur: 5.6s;\n}\n\n.gb-bar-shell[data-risk="high"] {\n  --bar-orbit-grad: conic-gradient(\n    from 0deg,\n    rgba(235, 92, 82, 0.14) 0deg,\n    rgba(235, 92, 82, 0.16) 195deg,\n    rgba(229, 73, 63, 0.58) 248deg,\n    rgba(244, 128, 118, 0.88) 286deg,\n    rgba(255, 184, 176, 0.96) 312deg,\n    rgba(235, 92, 82, 0.62) 338deg,\n    rgba(235, 92, 82, 0.14) 360deg\n  );\n}\n\n.gb-bar-halo,\n.gb-bar-ring {\n  --glow-op: 1;\n  position: absolute;\n  pointer-events: none;\n  overflow: hidden;\n  border-radius: 999px;\n  opacity: var(--glow-op);\n}\n\n.gb-bar-halo {\n  --glow-op: 0.54;\n  inset: -2px;\n  filter: blur(10px);\n  z-index: -2;\n}\n\n.gb-root[data-theme="light"] .gb-bar-halo {\n  --glow-op: 0.36;\n}\n\n.gb-bar-ring {\n  inset: 0;\n  z-index: -1;\n}\n\n.gb-bar-shell[data-glow="on"] .gb-bar-halo,\n.gb-bar-shell[data-glow="on"] .gb-bar-ring {\n  animation: gb-bar-glow-in 340ms ease-out both;\n}\n\n.gb-bar-shell[data-glow="fading"] .gb-bar-halo,\n.gb-bar-shell[data-glow="fading"] .gb-bar-ring {\n  animation: gb-bar-glow-out 1100ms cubic-bezier(0.22, 1, 0.36, 1) forwards;\n}\n\n/* 上方弹出卡片时，下方灵动岛/控制条光晕暂停旋转，转为柔和对称的静止光环 */\n.gb-bar-shell[data-glow-paused="true"] .gb-bar-orbit {\n  left: 0;\n  top: 0;\n  width: 100%;\n  height: 100%;\n  min-width: 0;\n  min-height: 0;\n  aspect-ratio: auto;\n  transform: none;\n  animation: none;\n  background: linear-gradient(\n    90deg,\n    rgba(62, 118, 255, 0.24) 0%,\n    rgba(104, 162, 255, 0.68) 32%,\n    rgba(168, 208, 255, 0.84) 50%,\n    rgba(104, 162, 255, 0.68) 68%,\n    rgba(62, 118, 255, 0.24) 100%\n  );\n}\n.gb-bar-shell[data-glow-paused="true"][data-risk="high"] .gb-bar-orbit {\n  background: linear-gradient(\n    90deg,\n    rgba(235, 92, 82, 0.24) 0%,\n    rgba(244, 128, 118, 0.68) 32%,\n    rgba(255, 184, 176, 0.84) 50%,\n    rgba(244, 128, 118, 0.68) 68%,\n    rgba(235, 92, 82, 0.24) 100%\n  );\n}\n.gb-bar-shell[data-glow-paused="true"] .gb-bar-halo {\n  --glow-op: 0.34;\n}\n.gb-bar-shell[data-glow-paused="true"] .gb-bar-live-dot {\n  animation: none;\n}\n.gb-root[data-theme="light"] .gb-bar-shell[data-glow-paused="true"] .gb-bar-halo {\n  --glow-op: 0.22;\n}\n\n.gb-bar-orbit {\n  position: absolute;\n  left: 50%;\n  top: 50%;\n  width: 150%;\n  min-width: 960px;\n  min-height: 960px;\n  aspect-ratio: 1;\n  background: var(--bar-orbit-grad);\n  transform: translate(-50%, -50%) rotate(0deg);\n  animation: gb-orbit var(--bar-orbit-dur) linear infinite;\n  will-change: transform;\n}\n\n@keyframes gb-bar-glow-in {\n  from { opacity: 0; }\n  to { opacity: var(--glow-op, 1); }\n}\n\n@keyframes gb-bar-glow-out {\n  from { opacity: var(--glow-op, 1); }\n  to { opacity: 0; }\n}\n\n@keyframes gb-bar-border-return {\n  from { border-color: transparent; }\n  to { border-color: var(--border-strong); }\n}\n\n@keyframes gb-bar-island-border-return {\n  from { border-color: transparent; }\n  to { border-color: var(--island-border, rgba(255, 255, 255, 0.26)); }\n}\n\n@keyframes gb-live-pulse {\n  0% { box-shadow: 0 0 0 0 rgba(104, 162, 255, 0.65); }\n  70% { box-shadow: 0 0 0 5px rgba(104, 162, 255, 0); }\n  100% { box-shadow: 0 0 0 0 rgba(104, 162, 255, 0); }\n}\n\n@media (prefers-reduced-motion: reduce) {\n  .gb-bar-orbit {\n    animation: none;\n    background: color-mix(in srgb, var(--cobalt) 44%, transparent);\n  }\n  .gb-bar-shell[data-risk="high"] .gb-bar-orbit {\n    background: color-mix(in srgb, var(--danger) 48%, transparent);\n  }\n}\n\n.gb-bar {\n  position: relative;\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  padding: 5px 8px 5px 13px;\n  border-radius: 999px;\n  background: var(--bg);\n  border: 1px solid var(--border-strong);\n  box-shadow: 0 0 18px -8px rgba(75, 128, 255, 0.16), var(--shadow-bar);\n  font-size: 11.5px;\n  color: var(--ink-sec);\n  white-space: nowrap;\n  overflow: hidden;\n  transition: background-color 260ms ease, border-color 720ms ease, box-shadow 780ms ease, padding 260ms ease;\n}\n\n/* 旋转光晕亮起时隐藏静态描边，让 1.5px 流动光环无缝充当机身发光边框；熄灭淡出期间柔和接回原边框 */\n.gb-bar-shell[data-glow="on"] .gb-bar {\n  border-color: transparent;\n  box-shadow: none;\n}\n\n.gb-bar-shell[data-glow="on"] .gb-bar[data-island="true"] {\n  border-color: transparent;\n  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.08);\n}\n\n.gb-bar-shell[data-glow="fading"] .gb-bar {\n  animation: gb-bar-border-return 980ms ease both;\n}\n\n.gb-bar-shell[data-glow="fading"] .gb-bar[data-island="true"] {\n  animation: gb-bar-island-border-return 980ms ease both;\n}\n\n.gb-bar-live-group {\n  display: inline-flex;\n  align-items: center;\n  gap: 6px;\n  height: 22px;\n  border: 0;\n  background: transparent;\n  max-width: 100%;\n  min-width: 0;\n  flex: 0 1 auto;\n  animation: gb-enter 160ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n\n.gb-bar-live-group[data-risk="high"] {\n  background: transparent;\n  border: 0;\n}\n\n.gb-bar-live {\n  display: inline-flex;\n  align-items: center;\n  gap: 5px;\n  height: 22px;\n  padding: 0 2px;\n  border-radius: 0;\n  background: transparent;\n  border: 0;\n  color: var(--ink-sec);\n  font-size: 11.5px;\n  font-weight: 480;\n  white-space: nowrap;\n  max-width: 100%;\n  min-width: 0;\n  flex: 0 1 auto;\n  overflow: hidden;\n  text-overflow: ellipsis;\n  animation: gb-enter 160ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n\n.gb-bar-live-group .gb-bar-live {\n  height: 100%;\n  border: 0;\n  border-radius: 0;\n  background: transparent;\n  padding: 0 2px;\n  animation: none;\n}\n\n.gb-bar-live-text {\n  overflow: hidden;\n  text-overflow: ellipsis;\n  white-space: nowrap;\n}\n\n@keyframes gb-live-fade-out {\n  from {\n    opacity: 1;\n    transform: translateY(0);\n  }\n  to {\n    opacity: 0;\n    transform: translateY(1px);\n  }\n}\n\n.gb-bar-live[data-fading="true"] {\n  animation: gb-live-fade-out 1200ms cubic-bezier(0.22, 1, 0.36, 1) forwards;\n}\n\n.gb-bar-live[data-risk="high"] {\n  background: transparent;\n  border: 0;\n  color: var(--danger);\n  font-weight: 540;\n}\n\n.gb-bar-live-group[data-risk="high"] .gb-bar-live {\n  background: transparent;\n}\n\n.gb-bar-live-dot {\n  width: 6px;\n  height: 6px;\n  border-radius: 50%;\n  flex: none;\n  background: var(--cobalt);\n  animation: gb-live-pulse 1.5s ease-out infinite;\n}\n\n.gb-bar-live[data-risk="high"] .gb-bar-live-dot {\n  background: var(--danger);\n}\n\n.gb-stop-pill {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  gap: 3px;\n  height: 20px;\n  padding: 0 6px;\n  border: 1px solid color-mix(in srgb, var(--danger) 32%, transparent);\n  border-radius: 999px;\n  background: var(--danger-soft);\n  color: var(--danger);\n  font-size: 11px;\n  font-weight: 580;\n  white-space: nowrap;\n  flex: none;\n  cursor: pointer;\n  transition: background-color 0.14s ease, color 0.14s ease, transform 0.1s ease;\n}\n.gb-stop-pill:hover:not(:disabled) {\n  background: color-mix(in srgb, var(--danger) 24%, transparent);\n}\n.gb-stop-pill:active:not(:disabled) { transform: scale(0.94); }\n.gb-stop-pill:disabled { opacity: 0.6; cursor: default; }\n.gb-stop-sq {\n  width: 6.5px;\n  height: 6.5px;\n  border-radius: 1.5px;\n  background: currentColor;\n  flex: none;\n}\n\n/* 顶部灵动岛形态（首页停泊）：同节点单结构，紧凑态与展开态通过外框宽 + 内部抽屉区双向对称过渡 */\n.gb-bar[data-island="true"] {\n  --island-border: rgba(255, 255, 255, 0.26);\n  justify-content: flex-start;\n  background: #090a0e;\n  border-color: var(--island-border);\n  padding: 5px 10px 5px 14px;\n  gap: 0;\n  box-shadow: 0 2px 10px rgba(0, 0, 0, 0.36);\n}\n\n.gb-root[data-theme="light"] .gb-bar[data-island="true"] {\n  --island-border: rgba(15, 23, 42, 0.24);\n  background: #ffffff;\n  border-color: var(--island-border);\n  box-shadow: 0 2px 8px rgba(15, 23, 42, 0.1);\n}\n\n.gb-bar[data-island="true"] .gb-brand-pill {\n  gap: 7px;\n  margin-right: 0;\n  font-size: 12px;\n  line-height: 20px;\n  flex: none;\n}\n.gb-bar[data-island="true"] .gb-brand-pill img,\n.gb-bar[data-island="true"] .gb-brand-pill svg {\n  width: 15px;\n  height: 15px;\n  flex: none;\n}\n\n/* 顶部灵动岛右侧抽屉区：展开时向外滑出显露，收回时留在 DOM 内向内滑回并淡出，绝不瞬间消失 */\n.gb-bar[data-island="true"] .gb-island-extra {\n  display: inline-flex;\n  align-items: center;\n  gap: 6px;\n  flex: none;\n  white-space: nowrap;\n  padding-left: 7px;\n  opacity: 1;\n  transform: translateX(0);\n  visibility: visible;\n  transition:\n    opacity 220ms ease 45ms,\n    transform 340ms cubic-bezier(0.22, 1, 0.36, 1),\n    visibility 0ms linear 0ms;\n}\n\n/* 顶部灵动岛默认收拢态：左右严格对称（左 14px + 图标与名称 + 右 14px），悬停/点击/有活动时双向抽屉展开/收回 */\n.gb-bar[data-island="true"][data-island-compact="true"] {\n  padding: 5px 14px;\n  cursor: pointer;\n}\n.gb-bar[data-island="true"][data-island-compact="true"]:hover {\n  background: #101219;\n  border-color: rgba(255, 255, 255, 0.42);\n}\n.gb-root[data-theme="light"] .gb-bar[data-island="true"][data-island-compact="true"]:hover {\n  background: #f8fafd;\n  border-color: rgba(15, 23, 42, 0.38);\n}\n.gb-bar[data-island="true"][data-island-compact="true"] .gb-island-extra {\n  opacity: 0;\n  transform: translateX(-10px);\n  visibility: hidden;\n  pointer-events: none;\n  transition:\n    opacity 210ms ease 25ms,\n    transform 300ms cubic-bezier(0.32, 0.94, 0.54, 1),\n    visibility 0ms linear 250ms;\n}\n.gb-bar-btn-text-cap {\n  display: inline-block;\n  max-width: 148px;\n  overflow: hidden;\n  text-overflow: ellipsis;\n  white-space: nowrap;\n}\n.gb-bar[data-island="true"] .gb-bar-btn-text-cap {\n  max-width: 164px;\n}\n\n/* 返程飞回顶部灵动岛前半程：平滑淡出右侧扩展抽屉，随后自然切回居中紧凑小药丸 */\n.gb-bar[data-shuttle-returning="true"] .gb-island-extra,\n.gb-bar[data-shuttle-returning="true"] .gb-bar-right,\n.gb-bar[data-shuttle-returning="true"] .gb-island-sep,\n.gb-bar[data-shuttle-returning="true"] .gb-dot {\n  opacity: 0;\n  transform: translateX(-8px);\n  transition: opacity 150ms ease, transform 200ms ease;\n  pointer-events: none;\n}\n\n.gb-bar-left {\n  display: flex;\n  align-items: center;\n  gap: 6px;\n  flex-wrap: nowrap;\n  flex: 1 1 auto;\n  min-width: 0;\n  overflow: visible;\n}\n\n.gb-bar-left[data-records-trigger="true"] {\n  height: 25px;\n  padding: 0 8px 0 5px;\n  margin-left: -5px;\n  border-radius: 999px;\n  cursor: pointer;\n  transition: background-color 0.14s ease;\n}\n\n.gb-bar-left[data-records-trigger="true"]:hover {\n  background: color-mix(in srgb, var(--bg-elev) 72%, transparent);\n}\n\n.gb-bar-left[data-records-trigger="true"][data-active="true"] {\n  background: var(--bg-elev);\n}\n\n.gb-bar-left[data-records-trigger="true"]:hover .gb-bar-live {\n  color: var(--ink);\n}\n\n.gb-bar-records-hint {\n  font-size: 11px;\n  font-weight: 450;\n  color: var(--ink-muted);\n  opacity: 0;\n  transition: opacity 0.16s ease;\n  pointer-events: none;\n  user-select: none;\n  white-space: nowrap;\n}\n\n.gb-bar-left[data-records-trigger="true"]:hover .gb-bar-records-hint,\n.gb-bar-left[data-records-trigger="true"]:focus-visible .gb-bar-records-hint {\n  opacity: 0.72;\n}\n\n.gb-bar-left[data-records-trigger="true"][data-active="true"] .gb-bar-records-hint {\n  opacity: 0.88;\n  color: var(--ink-sec);\n}\n\n.gb-bar-right {\n  display: flex;\n  align-items: center;\n  gap: 4px;\n  flex-wrap: nowrap;\n  flex: 0 0 auto;\n}\n\n.gb-island-sep {\n  display: none;\n  width: 1px;\n  height: 14px;\n  background: var(--border-strong);\n  flex: none;\n}\n\n.gb-bar[data-island="true"] .gb-island-sep {\n  display: inline-block;\n}\n\n.gb-brand-pill {\n  display: inline-flex;\n  align-items: center;\n  gap: 6px;\n  font-weight: 560;\n  letter-spacing: -0.01em;\n  color: var(--ink);\n  margin-right: 2px;\n}\n\n.gb-bar-sep {\n  width: 1px;\n  height: 12px;\n  background: var(--border-strong);\n  margin: 0 2px;\n  flex: none;\n}\n\n.gb-dot {\n  width: 6px;\n  height: 6px;\n  border-radius: 50%;\n  background: var(--ink-muted);\n  flex: none;\n}\n.gb-dot[data-s="ready"] {\n  background: var(--ok);\n  box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 20%, transparent);\n}\n.gb-dot[data-s="calling"] {\n  background: var(--cobalt);\n  animation: gb-live-pulse 1.5s ease-out infinite;\n}\n.gb-dot[data-s="calling-paused"] {\n  background: var(--cobalt);\n  box-shadow: 0 0 0 3px color-mix(in srgb, var(--cobalt) 22%, transparent);\n}\n.gb-dot[data-s="calling-high"] {\n  background: var(--danger);\n  box-shadow: 0 0 0 3px color-mix(in srgb, var(--danger) 24%, transparent);\n}\n.gb-dot[data-s="offline"] { background: var(--warn); }\n.gb-dot[data-s="error"] { background: var(--danger); }\n.gb-dot[data-absorb="true"] {\n  animation: gb-dot-absorb 620ms cubic-bezier(0.22, 1, 0.36, 1) both !important;\n}\n\n@keyframes gb-dot-absorb {\n  0% {\n    transform: scale(1);\n    box-shadow: 0 0 0 2px color-mix(in srgb, var(--cobalt) 32%, transparent);\n  }\n  42% {\n    transform: scale(1.65);\n    box-shadow: 0 0 12px 3px color-mix(in srgb, var(--cobalt) 72%, transparent);\n  }\n  100% {\n    transform: scale(1);\n    box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 20%, transparent);\n  }\n}\n\n.gb-bar-btn {\n  display: inline-flex;\n  align-items: center;\n  gap: 5px;\n  height: 25px;\n  padding: 0 9px;\n  border: 1px solid transparent;\n  border-radius: 999px;\n  background: transparent;\n  color: var(--ink-muted);\n  font-size: 11.5px;\n  font-weight: 520;\n  white-space: nowrap;\n  flex: none;\n  transition: background-color 0.14s ease, border-color 0.14s ease, color 0.14s ease;\n}\n.gb-bar-icon-btn {\n  padding: 0 6px;\n  min-width: 25px;\n  justify-content: center;\n  gap: 3px;\n}\n.gb-bar-count {\n  display: inline-block;\n  font-size: 10.5px;\n  font-weight: 620;\n  line-height: 1;\n  font-variant-numeric: tabular-nums;\n}\n.gb-bar-count[data-tick="true"] {\n  animation: gb-count-step 250ms cubic-bezier(0.22, 1, 0.36, 1) both;\n}\n@keyframes gb-count-step {\n  0% { opacity: 0.35; transform: translateY(-4px) scale(1.22); }\n  100% { opacity: 1; transform: translateY(0) scale(1); }\n}\n\n/* 激活按钮形态变换：插头旋转融合成小点 -> 变色为绿 -> 展开成对号 */\n.gb-bar-btn[data-morphing="true"] {\n  animation: gb-act-btn-morph 1150ms cubic-bezier(0.22, 1, 0.36, 1) both;\n}\n@keyframes gb-act-btn-morph {\n  0%, 36% {\n    background: var(--cobalt-soft);\n    border-color: color-mix(in srgb, var(--cobalt) 30%, transparent);\n    color: var(--cobalt-ink);\n  }\n  64%, 100% {\n    background: var(--ok-soft);\n    border-color: color-mix(in srgb, var(--ok) 32%, transparent);\n    color: var(--ok);\n  }\n}\n.gb-act-morph {\n  position: relative;\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  width: 13px;\n  height: 13px;\n}\n.gb-act-plug,\n.gb-act-check,\n.gb-act-dot {\n  position: absolute;\n  inset: 0;\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  pointer-events: none;\n}\n.gb-act-plug {\n  color: var(--cobalt-ink);\n  animation: gb-act-plug-spin 1150ms cubic-bezier(0.4, 0, 0.2, 1) both;\n}\n@keyframes gb-act-plug-spin {\n  0% { opacity: 1; transform: rotate(0deg) scale(1); }\n  34% { opacity: 0; transform: rotate(240deg) scale(0.12); }\n  100% { opacity: 0; transform: rotate(240deg) scale(0); }\n}\n.gb-act-dot {\n  width: 6px;\n  height: 6px;\n  margin: auto;\n  border-radius: 50%;\n  background: var(--cobalt);\n  box-shadow: 0 0 8px color-mix(in srgb, var(--cobalt) 60%, transparent);\n  animation: gb-act-dot-morph 1150ms cubic-bezier(0.22, 1, 0.36, 1) both;\n}\n@keyframes gb-act-dot-morph {\n  0%, 18% { opacity: 0; transform: scale(0.2); background: var(--cobalt); }\n  36% {\n    opacity: 1;\n    transform: scale(1.15);\n    background: var(--cobalt);\n    box-shadow: 0 0 8px color-mix(in srgb, var(--cobalt) 65%, transparent);\n  }\n  58% {\n    opacity: 1;\n    transform: scale(1.3);\n    background: var(--ok);\n    box-shadow: 0 0 12px color-mix(in srgb, var(--ok) 78%, transparent);\n  }\n  72%, 100% {\n    opacity: 0;\n    transform: scale(0.25);\n    background: var(--ok);\n    box-shadow: 0 0 0 transparent;\n  }\n}\n.gb-act-check {\n  color: var(--ok);\n  animation: gb-act-check-expand 1150ms cubic-bezier(0.22, 1, 0.36, 1) both;\n}\n.gb-act-check svg path {\n  stroke-dasharray: 28;\n  stroke-dashoffset: 28;\n  animation: gb-act-check-draw 1150ms cubic-bezier(0.22, 1, 0.36, 1) both;\n}\n@keyframes gb-act-check-expand {\n  0%, 58% { opacity: 0; transform: scale(0.3) rotate(-26deg); }\n  82% { opacity: 1; transform: scale(1.12) rotate(4deg); }\n  100% { opacity: 1; transform: scale(1) rotate(0deg); }\n}\n@keyframes gb-act-check-draw {\n  0%, 60% { stroke-dashoffset: 28; }\n  94%, 100% { stroke-dashoffset: 0; }\n}\n\n/* 消息归零粒子飞向最左侧光点层 */\n.gb-particle-layer {\n  position: absolute;\n  inset: 0;\n  pointer-events: none;\n  overflow: visible;\n  z-index: 8;\n}\n.gb-note-particle {\n  position: absolute;\n  left: 0;\n  top: 0;\n  border-radius: 50%;\n  background: var(--cobalt);\n  box-shadow: 0 0 7px color-mix(in srgb, var(--cobalt) 85%, transparent);\n  will-change: transform, opacity;\n  animation: gb-particle-fly var(--dur, 580ms) cubic-bezier(0.32, 0.08, 0.24, 1) var(--delay, 0ms) forwards;\n}\n.gb-note-particle[data-tone="warn"] {\n  background: var(--warn);\n  box-shadow: 0 0 7px color-mix(in srgb, var(--warn) 85%, transparent);\n}\n@keyframes gb-particle-fly {\n  0% {\n    opacity: 0;\n    transform: translate3d(var(--sx), var(--sy), 0) scale(0.4);\n  }\n  18% {\n    opacity: 1;\n    transform: translate3d(var(--bx), var(--by), 0) scale(1.15);\n  }\n  62% {\n    opacity: 0.95;\n    transform: translate3d(var(--mx), var(--my), 0) scale(0.9);\n  }\n  92% {\n    opacity: 0.85;\n    transform: translate3d(var(--tx), var(--ty), 0) scale(0.55);\n  }\n  100% {\n    opacity: 0;\n    transform: translate3d(var(--tx), var(--ty), 0) scale(0.15);\n  }\n}\n\n@media (prefers-reduced-motion: reduce) {\n  .gb-bar-btn[data-morphing="true"],\n  .gb-act-plug,\n  .gb-act-dot,\n  .gb-act-check,\n  .gb-act-check svg path,\n  .gb-bar-count[data-tick="true"],\n  .gb-dot[data-absorb="true"],\n  .gb-note-particle {\n    animation: none !important;\n  }\n}\n.gb-bar-btn:hover { background: var(--bg-elev); color: var(--ink); }\n.gb-bar-btn[data-active="true"] {\n  background: var(--bg-elev);\n  border-color: var(--border-strong);\n  color: var(--ink);\n}\n.gb-bar-btn[data-tone="cobalt"] {\n  background: var(--cobalt-soft);\n  border-color: color-mix(in srgb, var(--cobalt) 26%, transparent);\n  color: var(--cobalt-ink);\n  font-weight: 580;\n}\n.gb-bar-btn[data-tone="cobalt"]:hover {\n  background: color-mix(in srgb, var(--cobalt) 24%, transparent);\n}\n.gb-bar-btn[data-tone="warn"] {\n  background: var(--warn-soft);\n  border-color: color-mix(in srgb, var(--warn) 26%, transparent);\n  color: var(--warn);\n  font-weight: 560;\n}\n.gb-bar-btn[data-tone="auto"] {\n  background: var(--auto-soft);\n  border-color: var(--auto-border);\n  color: var(--auto-ink);\n  font-weight: 560;\n}\n.gb-bar-btn[data-tone="auto"]:hover {\n  background: color-mix(in srgb, var(--auto) 20%, transparent);\n  border-color: color-mix(in srgb, var(--auto) 44%, transparent);\n}\n.gb-bar-btn[data-tone="danger"] {\n  background: var(--danger-soft);\n  border-color: color-mix(in srgb, var(--danger) 28%, transparent);\n  color: var(--danger);\n  font-weight: 560;\n}\n.gb-bar-btn[data-tone="ok"] {\n  background: var(--ok-soft);\n  border-color: color-mix(in srgb, var(--ok) 32%, transparent);\n  color: var(--ok);\n  font-weight: 580;\n}\n\n.gb-connector-picker {\n  width: 100%;\n  max-width: 460px;\n  align-self: center;\n  padding: 13px 15px;\n  border-radius: 16px;\n  background: var(--bg-grad);\n  border: 1px solid var(--border-strong);\n  box-shadow: var(--inner-highlight), var(--shadow);\n  display: flex;\n  flex-direction: column;\n  gap: 10px;\n  animation: gb-enter 160ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n.gb-connector-picker-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 10px;\n}\n.gb-connector-picker-title {\n  display: inline-flex;\n  align-items: center;\n  gap: 7px;\n  font-size: 13px;\n  font-weight: 600;\n  color: var(--ink);\n}\n.gb-connector-picker-sub {\n  margin: 0;\n  font-size: 12px;\n  line-height: 1.5;\n  color: var(--ink-sec);\n}\n.gb-connector-chips {\n  display: flex;\n  flex-wrap: wrap;\n  gap: 7px;\n}\n.gb-connector-chip {\n  display: inline-flex;\n  align-items: center;\n  gap: 6px;\n  height: 30px;\n  padding: 0 12px;\n  border-radius: 999px;\n  border: 1px solid color-mix(in srgb, var(--cobalt) 34%, var(--border-strong));\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n  font-size: 12px;\n  font-weight: 560;\n  transition: background-color 0.14s ease, border-color 0.14s ease;\n}\n.gb-connector-chip:hover {\n  background: color-mix(in srgb, var(--cobalt) 24%, transparent);\n  border-color: color-mix(in srgb, var(--cobalt) 55%, transparent);\n}\n.gb-connector-inline-form {\n  display: flex;\n  align-items: center;\n  gap: 8px;\n}\n.gb-connector-inline-form .gb-ws-input {\n  flex: 1 1 auto;\n  min-width: 0;\n}\n.gb-connector-inline-form .gb-btn-primary {\n  flex: none;\n  white-space: nowrap;\n}\n\n.gb-toast {\n  display: inline-flex;\n  align-items: center;\n  align-self: center;\n  max-width: 100%;\n  gap: 6px;\n  padding: 7px 13px;\n  border-radius: 999px;\n  background: var(--bg-elev);\n  border: 1px solid var(--border-strong);\n  color: var(--ink);\n  font-size: 12px;\n  font-weight: 500;\n  box-shadow: var(--inner-highlight), var(--shadow);\n  animation: gb-enter 150ms cubic-bezier(0.2, 0.85, 0.25, 1);\n}\n.gb-toast[data-tone="ok"] {\n  background: color-mix(in srgb, var(--ok) 18%, var(--bg-elev));\n  border-color: color-mix(in srgb, var(--ok) 38%, var(--border-strong));\n  color: var(--ok);\n}\n.gb-toast[data-tone="error"] {\n  background: var(--danger-solid);\n  border-color: transparent;\n  color: #ffffff;\n}\n\n/* ========================================================\n * 4. 首次未安装 / 服务离线 3 步新手引导卡片\n * ======================================================== */\n.gb-setup {\n  display: flex;\n  flex-direction: column;\n  gap: 11px;\n}\n\n.gb-setup-intro {\n  margin: 0;\n  font-size: 12.5px;\n  color: var(--ink-sec);\n  line-height: 1.55;\n}\n\n.gb-setup-list {\n  display: flex;\n  flex-direction: column;\n  gap: 8px;\n}\n\n.gb-setup-step {\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-radius: 12px;\n  padding: 9px 11px;\n}\n\n.gb-setup-head {\n  display: flex;\n  align-items: center;\n  gap: 8px;\n  margin-bottom: 6px;\n}\n\n.gb-setup-num {\n  width: 19px;\n  height: 19px;\n  border-radius: 50%;\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n  font-size: 11px;\n  font-weight: 600;\n  flex: none;\n}\n\n.gb-setup-title {\n  font-size: 12.5px;\n  font-weight: 560;\n  color: var(--ink);\n}\n\n.gb-setup-cmd-row {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  padding: 6px 8px;\n  border-radius: 8px;\n  background: var(--bg);\n  border: 1px solid var(--border);\n}\n\n.gb-setup-cmd {\n  font-family: var(--mono);\n  font-size: 11.5px;\n  color: var(--code-accent);\n  overflow-wrap: anywhere;\n  line-height: 1.4;\n}\n\n.gb-copy-btn {\n  flex: none;\n  height: 24px;\n  padding: 0 10px;\n  border-radius: 999px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-elev);\n  color: var(--ink);\n  font-size: 11px;\n  font-weight: 540;\n}\n.gb-copy-btn:hover { background: var(--bg-hover); }\n\n.gb-setup-foot {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  flex-wrap: wrap;\n}\n\n/* ========================================================\n * 5. 中途插话（owner_notes）抽屉样式\n * ======================================================== */\n.gb-notes-wrap {\n  display: flex;\n  flex-direction: column;\n  gap: 10px;\n}\n\n.gb-notes-bar {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  flex-wrap: wrap;\n}\n\n.gb-notes-seg {\n  display: inline-flex;\n  padding: 2px;\n  border-radius: 999px;\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  gap: 2px;\n}\n\n.gb-notes-seg-btn {\n  border: 0;\n  background: transparent;\n  color: var(--ink-muted);\n  border-radius: 999px;\n  padding: 3px 10px;\n  font-size: 11.5px;\n  font-weight: 520;\n  cursor: pointer;\n  transition: background-color 0.14s ease, color 0.14s ease;\n}\n\n.gb-notes-seg-btn[aria-pressed="true"][data-mode="note"] {\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n  font-weight: 600;\n}\n\n.gb-notes-seg-btn[aria-pressed="true"][data-mode="steer"] {\n  background: var(--danger-soft);\n  color: var(--danger);\n  font-weight: 600;\n}\n\n.gb-notes-hint {\n  margin: 0;\n  font-size: 11.5px;\n  color: var(--ink-muted);\n  line-height: 1.45;\n}\n\n.gb-notes-hint[data-mode="steer"] {\n  color: var(--danger);\n}\n\n.gb-notes-select {\n  width: 100%;\n  height: 30px;\n  padding: 0 9px;\n  border-radius: 9px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-deep);\n  color: var(--ink);\n  font: inherit;\n  font-size: 12px;\n}\n\n.gb-notes-composer {\n  display: flex;\n  flex-direction: column;\n  gap: 7px;\n}\n\n.gb-notes-textarea {\n  width: 100%;\n  box-sizing: border-box;\n  min-height: 54px;\n  resize: vertical;\n  padding: 8px 10px;\n  border-radius: 10px;\n  border: 1px solid var(--border-strong);\n  background: var(--bg-deep);\n  color: var(--ink);\n  font: inherit;\n  font-size: 12.5px;\n  line-height: 1.45;\n}\n\n.gb-notes-textarea:focus {\n  outline: none;\n  border-color: var(--cobalt);\n}\n\n.gb-notes-actions {\n  display: flex;\n  align-items: center;\n  justify-content: flex-end;\n  gap: 8px;\n}\n\n.gb-notes-list {\n  display: flex;\n  flex-direction: column;\n  gap: 7px;\n}\n\n.gb-note-row {\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-radius: 11px;\n  padding: 8px 10px;\n  display: flex;\n  flex-direction: column;\n  gap: 5px;\n}\n\n.gb-note-row[data-status="queued"][data-mode="steer"] {\n  border-color: color-mix(in srgb, var(--danger) 40%, var(--border));\n}\n\n.gb-note-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 6px;\n}\n\n.gb-note-tags {\n  display: inline-flex;\n  align-items: center;\n  gap: 5px;\n}\n\n.gb-note-time {\n  font-size: 11px;\n  color: var(--ink-muted);\n}\n\n.gb-note-text {\n  margin: 0;\n  font-size: 12.5px;\n  color: var(--ink);\n  line-height: 1.45;\n  white-space: pre-wrap;\n  overflow-wrap: anywhere;\n}\n\n.gb-note-foot {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n}\n\n.gb-note-meta {\n  font-size: 11px;\n  color: var(--ink-muted);\n  overflow-wrap: anywhere;\n}\n\n/* ========================================================\n * 6. 当前会话权限（session.mode）\n * ======================================================== */\n.gb-session-box {\n  background: var(--bg-deep);\n  border: 1px solid var(--border);\n  border-radius: 12px;\n  padding: 10px 11px;\n  margin-bottom: 10px;\n  display: flex;\n  flex-direction: column;\n  gap: 7px;\n}\n\n.gb-session-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n}\n\n.gb-session-title {\n  margin: 0;\n  font-size: 12px;\n  font-weight: 600;\n  color: var(--ink);\n}\n\n.gb-session-seg {\n  display: grid;\n  grid-template-columns: repeat(4, minmax(0, 1fr));\n  gap: 2px;\n  padding: 2px;\n  border-radius: 999px;\n  background: var(--bg);\n  border: 1px solid var(--border);\n}\n\n.gb-session-seg-btn {\n  border: 0;\n  background: transparent;\n  color: var(--ink-muted);\n  border-radius: 999px;\n  padding: 4px 4px;\n  font-size: 11px;\n  font-weight: 520;\n  cursor: pointer;\n  transition: background-color 0.14s ease, color 0.14s ease;\n}\n\n.gb-session-seg-btn:disabled {\n  opacity: 0.45;\n  cursor: default;\n}\n\n.gb-session-seg-btn[aria-pressed="true"] {\n  background: var(--cobalt-soft);\n  color: var(--cobalt-ink);\n  font-weight: 600;\n}\n\n.gb-session-seg-btn[aria-pressed="true"][data-mode="disabled"] {\n  background: var(--danger-soft);\n  color: var(--danger);\n}\n\n.gb-session-hint {\n  margin: 0;\n  font-size: 11px;\n  color: var(--ink-muted);\n  line-height: 1.45;\n}\n\n/* ========================================================\n * 7. 仓库版本更新提醒（克制角标 + 设置抽屉横幅 + 底部版本行）\n * ======================================================== */\n.gb-update-dot {\n  width: 6px;\n  height: 6px;\n  border-radius: 50%;\n  background: var(--cobalt);\n  box-shadow: 0 0 0 2px color-mix(in srgb, var(--cobalt) 26%, transparent);\n  flex: none;\n  margin-left: 1px;\n}\n\n.gb-update-banner {\n  display: flex;\n  flex-direction: column;\n  gap: 7px;\n  padding: 10px 11px;\n  margin-bottom: 10px;\n  border-radius: 12px;\n  background: var(--cobalt-soft);\n  border: 1px solid color-mix(in srgb, var(--cobalt) 30%, transparent);\n}\n\n.gb-update-banner-head {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n}\n\n.gb-update-banner-title {\n  margin: 0;\n  font-size: 12.5px;\n  font-weight: 620;\n  color: var(--cobalt-ink);\n}\n\n.gb-update-banner-ver {\n  font-size: 11px;\n  color: var(--ink-muted);\n  font-family: var(--mono);\n}\n\n.gb-update-banner-sub {\n  margin: 0;\n  font-size: 11.5px;\n  color: var(--ink-sec);\n  line-height: 1.45;\n}\n\n.gb-update-banner-actions {\n  display: flex;\n  align-items: center;\n  gap: 6px;\n  flex-wrap: wrap;\n}\n\n.gb-update-link-btn {\n  display: inline-flex;\n  align-items: center;\n  justify-content: center;\n  height: 26px;\n  padding: 0 11px;\n  border-radius: 8px;\n  background: var(--cobalt-grad);\n  color: #fff;\n  font-size: 11.5px;\n  font-weight: 580;\n  text-decoration: none;\n  transition: filter 0.14s ease;\n}\n\n.gb-update-link-btn:hover {\n  filter: brightness(1.06);\n}\n\n.gb-version-foot {\n  display: flex;\n  align-items: center;\n  justify-content: space-between;\n  gap: 8px;\n  margin-top: 10px;\n  padding-top: 9px;\n  border-top: 1px solid var(--border);\n  font-size: 11px;\n  color: var(--ink-muted);\n}\n\n.gb-version-meta {\n  display: inline-flex;\n  align-items: center;\n  gap: 6px;\n  min-width: 0;\n  overflow: hidden;\n  text-overflow: ellipsis;\n  white-space: nowrap;\n}\n\n.gb-version-actions {\n  display: inline-flex;\n  align-items: center;\n  gap: 8px;\n  flex: none;\n}\n\n.gb-version-link {\n  border: 0;\n  padding: 0;\n  background: transparent;\n  color: var(--cobalt-ink);\n  font-size: 11px;\n  font-weight: 540;\n  text-decoration: none;\n  cursor: pointer;\n}\n\n.gb-version-link:hover:not(:disabled) {\n  text-decoration: underline;\n}\n\n.gb-version-link:disabled {\n  opacity: 0.5;\n  cursor: default;\n}\n';

// src/overlay/project_dock.js
import { getLang } from "./i18n.js";
import { el as el5 } from "./renderers.js";
var ENHANCEMENTS_STORAGE_KEY = "axon_ext_enhancements_v1";
var CHAT_MAP_STORAGE_KEY = "axon_ext_project_chat_map_v1";
var OBSERVER_THROTTLE_MS = 650;
var MAX_AUTO_TASK_ATTEMPTS = 3;
var FORBIDDEN_AUTO_CLICK_RE = /允许|同意|确认|授权|批准|放行|删除|提交|发送|始终|覆盖|allow|approve|confirm|consent|authorize|grant|delete|submit|send|always/i;
var TASK_MODE_TRIGGER_RE = /^(?:模式|mode|工具|tools|常规|默认|快速|fast|pro|thinking|思考)$/i;
var TASK_MODE_OPTION_RE = /^(?:任务|task|tasks|代理|agent|agent mode|任务模式)$/i;
var PROJECT_DOCK_CSS = `
.axon-pd-layer{position:fixed;left:10px;top:76px;z-index:2147482900;pointer-events:none;font-family:system-ui,-apple-system,sans-serif;}
.axon-pd-dock{pointer-events:auto;width:216px;max-height:56vh;display:flex;flex-direction:column;border-radius:12px;border:1px solid rgba(148,163,184,.24);background:rgba(18,22,30,.92);color:#eef2f7;box-shadow:0 10px 28px rgba(0,0,0,.32);overflow:hidden;font-size:12px;}
.axon-pd-layer[data-theme="light"] .axon-pd-dock{background:rgba(255,255,255,.95);color:#172033;border-color:rgba(15,23,42,.14);box-shadow:0 8px 24px rgba(15,23,42,.12);}
.axon-pd-dock[data-collapsed="true"]{width:auto;}
.axon-pd-head{display:flex;align-items:center;justify-content:space-between;gap:6px;padding:7px 9px;border-bottom:1px solid rgba(148,163,184,.16);}
.axon-pd-title{font-weight:600;font-size:12px;white-space:nowrap;}
.axon-pd-btn{border:1px solid rgba(148,163,184,.28);background:transparent;color:inherit;border-radius:6px;padding:2px 6px;font-size:11px;cursor:pointer;}
.axon-pd-body{padding:7px 9px;overflow-y:auto;display:flex;flex-direction:column;gap:7px;}
.axon-pd-group{display:flex;flex-direction:column;gap:3px;}
.axon-pd-group-head{display:flex;align-items:center;justify-content:space-between;gap:4px;font-size:11.5px;font-weight:600;opacity:.9;}
.axon-pd-chat-list{list-style:none;margin:0;padding:0;display:flex;flex-direction:column;gap:2px;}
.axon-pd-chat-btn{width:100%;text-align:left;border:none;background:transparent;color:inherit;padding:3px 5px;border-radius:6px;font-size:11.5px;cursor:pointer;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;opacity:.85;}
.axon-pd-chat-btn:hover{background:rgba(59,130,246,.16);opacity:1;}
.axon-pd-empty{font-size:11px;opacity:.65;}
`;
function normalizeEnhancements(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return { projectDockEnabled: false, autoTaskModeEnabled: false };
  }
  const obj = (
    /** @type {Record<string, unknown>} */
    raw
  );
  return {
    projectDockEnabled: obj.projectDockEnabled === true,
    autoTaskModeEnabled: obj.autoTaskModeEnabled === true
  };
}
function isForbiddenAutoClickTarget(node) {
  if (!node) return true;
  if (node.closest?.("remy-confirmation-card-v2, remy-confirmation-card, [data-axon-host], [data-preview-consent-card]")) {
    return true;
  }
  const hint = [
    node.getAttribute?.("aria-label") || "",
    node.getAttribute?.("title") || "",
    node.getAttribute?.("data-action") || "",
    node.textContent || ""
  ].join(" ").trim();
  if (!hint) return true;
  return FORBIDDEN_AUTO_CLICK_RE.test(hint);
}
function scanGeminiHistoryLinks(doc) {
  if (!doc?.querySelectorAll) return [];
  const found = [];
  const seen = /* @__PURE__ */ new Set();
  const anchors = doc.querySelectorAll('nav a[href*="/app/"], aside a[href*="/app/"], a[href^="/app/"]');
  for (const anchor of anchors) {
    if (found.length >= 40) break;
    const href = anchor.getAttribute?.("href") || "";
    const match = href.match(/(\/(?:u\/\d+\/)?app\/[a-zA-Z0-9_-]+)/);
    if (!match) continue;
    const chatPath = match[1];
    if (seen.has(chatPath)) continue;
    seen.add(chatPath);
    const title = String(anchor.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 64) || chatPath;
    found.push({ path: chatPath, title });
  }
  return found;
}
function createProjectDockController(ctx) {
  let destroyed = false;
  let faulted = false;
  let collapsed = false;
  let autoDisabledReason = null;
  let config = { projectDockEnabled: false, autoTaskModeEnabled: false };
  let activeAc = null;
  let observer = null;
  let throttleTimer = null;
  let unsubStorage = null;
  let dockLayer = null;
  let chatProjectMap = {};
  const attemptedAutoPaths = /* @__PURE__ */ new Set();
  let autoAttempts = 0;
  function loadChatMap() {
    try {
      const raw = globalThis.localStorage?.getItem(CHAT_MAP_STORAGE_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        const clean = {};
        for (const [k, v] of Object.entries(parsed)) {
          if (typeof k === "string" && k.startsWith("/") && typeof v === "string" && v.trim()) {
            clean[k] = v.trim();
          }
        }
        chatProjectMap = clean;
      }
    } catch {
    }
  }
  function saveChatMap() {
    try {
      globalThis.localStorage?.setItem(CHAT_MAP_STORAGE_KEY, JSON.stringify(chatProjectMap));
    } catch {
    }
  }
  function unbindRuntime() {
    if (throttleTimer) {
      clearTimeout(throttleTimer);
      throttleTimer = null;
    }
    if (observer) {
      try {
        observer.disconnect();
      } catch {
      }
      observer = null;
    }
    if (activeAc) {
      try {
        activeAc.abort();
      } catch {
      }
      activeAc = null;
    }
    if (dockLayer) {
      try {
        dockLayer.remove();
      } catch {
      }
      dockLayer = null;
    }
  }
  function disableSelfSilently(reason) {
    autoDisabledReason = reason;
    if (observer) {
      try {
        observer.disconnect();
      } catch {
      }
      observer = null;
    }
  }
  function tryAutoSwitchTaskMode() {
    if (destroyed || faulted || !config.autoTaskModeEnabled || autoDisabledReason) return;
    try {
      const pathname = globalThis.location?.pathname || "/";
      if (attemptedAutoPaths.has(pathname)) return;
      if (autoAttempts >= MAX_AUTO_TASK_ATTEMPTS) {
        disableSelfSilently("selector_unavailable");
        return;
      }
      const candidates = document.querySelectorAll?.('button[aria-haspopup], [role="menuitem"], [role="option"]') ?? [];
      if (!candidates || candidates.length === 0) {
        autoAttempts += 1;
        if (autoAttempts >= MAX_AUTO_TASK_ATTEMPTS) {
          disableSelfSilently("selector_missing");
        }
        return;
      }
      for (const item of candidates) {
        const role = item.getAttribute?.("role") || "";
        if (role !== "menuitem" && role !== "option") continue;
        if (isForbiddenAutoClickTarget(item)) continue;
        const label = String(item.textContent ?? "").trim();
        if (TASK_MODE_OPTION_RE.test(label)) {
          attemptedAutoPaths.add(pathname);
          if (typeof /** @type {HTMLElement} */
          item.click === "function") {
            item.click();
          }
          return;
        }
      }
      let triggerFound = false;
      for (const btn of candidates) {
        if (btn.tagName !== "BUTTON") continue;
        if (isForbiddenAutoClickTarget(btn)) continue;
        const label = String(btn.getAttribute?.("aria-label") || btn.textContent || "").trim();
        if (TASK_MODE_TRIGGER_RE.test(label)) {
          triggerFound = true;
          break;
        }
      }
      if (!triggerFound) {
        autoAttempts += 1;
        if (autoAttempts >= MAX_AUTO_TASK_ATTEMPTS) {
          disableSelfSilently("mode_selector_not_found");
        }
      }
    } catch {
      faulted = true;
      unbindRuntime();
    }
  }
  function renderDock() {
    if (destroyed || faulted || !config.projectDockEnabled) {
      if (dockLayer) {
        try {
          dockLayer.remove();
        } catch {
        }
        dockLayer = null;
      }
      return;
    }
    try {
      if (!activeAc) activeAc = new AbortController();
      if (!dockLayer) {
        dockLayer = el5("div", {
          class: "axon-pd-layer",
          "data-axon-project-dock": "1",
          "data-theme": ctx.state.theme
        });
        ctx.topShadow.append(dockLayer);
      }
      const en = getLang() === "en";
      const rawWs = ctx.state.dashboard?.workspace;
      const projects = Array.isArray(ctx.state.dashboard?.projects) && ctx.state.dashboard.projects.length > 0 ? ctx.state.dashboard.projects : rawWs && (rawWs.id || rawWs.name) ? [{ id: String(rawWs.id || rawWs.name), name: String(rawWs.name || rawWs.id), readOnly: Boolean(rawWs.readOnly) }] : [];
      const historyLinks = scanGeminiHistoryLinks(document);
      const curPath = globalThis.location?.pathname || "/";
      const dock = el5("aside", {
        class: "axon-pd-dock",
        "data-collapsed": String(collapsed),
        "aria-label": en ? "Project Folders" : "项目文件夹栏"
      });
      const collapseBtn = el5("button", {
        type: "button",
        class: "axon-pd-btn",
        "data-axon-pd-action": "toggle-collapse",
        text: collapsed ? en ? "Open" : "展开" : en ? "Hide" : "收起"
      });
      collapseBtn.addEventListener(
        "click",
        (ev) => {
          if (ev.isTrusted === false || !ctx.isTrustedClick(ev)) return;
          ev.stopPropagation?.();
          collapsed = !collapsed;
          renderDock();
        },
        { signal: activeAc.signal }
      );
      dock.append(
        el5("div", { class: "axon-pd-head" }, [
          el5("span", { class: "axon-pd-title", text: en ? "Projects" : "项目栏" }),
          collapseBtn
        ])
      );
      if (!collapsed) {
        const body = el5("div", { class: "axon-pd-body" });
        if (projects.length === 0) {
          body.append(el5("div", { class: "axon-pd-empty", text: en ? "No local workspaces" : "暂无本地工作区" }));
        } else {
          for (const proj of projects) {
            const projChats = historyLinks.filter((link) => chatProjectMap[link.path] === proj.id);
            const group = el5("div", { class: "axon-pd-group", "data-project-id": proj.id });
            const assignBtn = el5("button", {
              type: "button",
              class: "axon-pd-btn",
              "data-axon-pd-assign": proj.id,
              text: en ? "+Chat" : "+归类"
            });
            assignBtn.addEventListener(
              "click",
              (ev) => {
                if (ev.isTrusted === false || !ctx.isTrustedClick(ev)) return;
                ev.stopPropagation?.();
                if (/^\/(?:u\/\d+\/)?app\/[a-zA-Z0-9_-]+$/.test(curPath)) {
                  chatProjectMap[curPath] = proj.id;
                  saveChatMap();
                  renderDock();
                }
              },
              { signal: activeAc.signal }
            );
            group.append(
              el5("div", { class: "axon-pd-group-head" }, [
                el5("span", { text: proj.id }),
                assignBtn
              ])
            );
            if (projChats.length > 0) {
              const ul = el5("ul", { class: "axon-pd-chat-list" });
              for (const chat of projChats) {
                const btn = el5("button", {
                  type: "button",
                  class: "axon-pd-chat-btn",
                  title: chat.title,
                  text: chat.title
                });
                btn.addEventListener(
                  "click",
                  (ev) => {
                    if (ev.isTrusted === false || !ctx.isTrustedClick(ev)) return;
                    ev.stopPropagation?.();
                    if (globalThis.location && typeof globalThis.location.assign === "function") {
                      globalThis.location.assign(chat.path);
                    }
                  },
                  { signal: activeAc.signal }
                );
                ul.append(el5("li", {}, [btn]));
              }
              group.append(ul);
            }
            body.append(group);
          }
        }
        dock.append(body);
      }
      dockLayer.replaceChildren(dock);
    } catch {
      faulted = true;
      unbindRuntime();
    }
  }
  function startIsolatedObserver() {
    if (destroyed || faulted || observer) return;
    if (!config.projectDockEnabled && !config.autoTaskModeEnabled) return;
    if (typeof MutationObserver !== "function") return;
    const root = document.querySelector?.("nav, aside, main") || document.body;
    if (!root) return;
    try {
      observer = new MutationObserver(() => {
        if (destroyed || faulted || document.hidden) return;
        if (throttleTimer) return;
        throttleTimer = setTimeout(() => {
          throttleTimer = null;
          if (destroyed || faulted || document.hidden) return;
          if (config.projectDockEnabled) renderDock();
          if (config.autoTaskModeEnabled) tryAutoSwitchTaskMode();
        }, OBSERVER_THROTTLE_MS);
      });
      observer.observe(root, { childList: true, subtree: true });
    } catch {
      faulted = true;
      unbindRuntime();
    }
  }
  function applyConfig(nextConfig) {
    if (destroyed || faulted) return;
    const norm = normalizeEnhancements(nextConfig);
    config = norm;
    unbindRuntime();
    autoDisabledReason = null;
    autoAttempts = 0;
    if (!config.projectDockEnabled && !config.autoTaskModeEnabled) {
      return;
    }
    activeAc = new AbortController();
    loadChatMap();
    if (config.projectDockEnabled) {
      renderDock();
    }
    if (config.autoTaskModeEnabled) {
      tryAutoSwitchTaskMode();
    }
    startIsolatedObserver();
  }
  function initStorageBinding() {
    try {
      if (typeof ctx.transport?.getEnhancements === "function") {
        Promise.resolve(ctx.transport.getEnhancements()).then((loaded) => {
          if (!destroyed && !faulted) applyConfig(normalizeEnhancements(loaded));
        }).catch(() => {
        });
      } else {
        const ext = globalThis.browser ?? globalThis.chrome;
        const area = ext?.storage?.local;
        if (area?.get) {
          if (globalThis.browser?.storage?.local?.get) {
            Promise.resolve(area.get(ENHANCEMENTS_STORAGE_KEY)).then((res) => {
              if (!destroyed && !faulted) {
                applyConfig(normalizeEnhancements(res?.[ENHANCEMENTS_STORAGE_KEY]));
              }
            }).catch(() => {
            });
          } else {
            area.get([ENHANCEMENTS_STORAGE_KEY], (res) => {
              if (!destroyed && !faulted) {
                applyConfig(normalizeEnhancements(res?.[ENHANCEMENTS_STORAGE_KEY]));
              }
            });
          }
        }
      }
      if (typeof ctx.transport?.onEnhancementsChange === "function") {
        unsubStorage = ctx.transport.onEnhancementsChange((nextVal) => {
          if (!destroyed && !faulted) applyConfig(normalizeEnhancements(nextVal));
        });
      } else {
        const onChanged = (globalThis.browser ?? globalThis.chrome)?.storage?.onChanged;
        if (onChanged?.addListener) {
          const listener = (changes, areaName) => {
            if (areaName !== "local" || !Object.prototype.hasOwnProperty.call(changes, ENHANCEMENTS_STORAGE_KEY)) {
              return;
            }
            if (!destroyed && !faulted) {
              applyConfig(normalizeEnhancements(changes[ENHANCEMENTS_STORAGE_KEY]?.newValue));
            }
          };
          onChanged.addListener(listener);
          unsubStorage = () => {
            try {
              onChanged.removeListener(listener);
            } catch {
            }
          };
        }
      }
    } catch {
      faulted = true;
      unbindRuntime();
    }
  }
  initStorageBinding();
  return {
    syncFromDashboard() {
      if (destroyed || faulted || !config.projectDockEnabled) return;
      renderDock();
    },
    setTheme(nextTheme) {
      if (dockLayer) {
        dockLayer.setAttribute("data-theme", nextTheme);
      }
    },
    onRouteChange(pathname) {
      if (destroyed || faulted) return;
      if (config.projectDockEnabled) renderDock();
      if (config.autoTaskModeEnabled && pathname) tryAutoSwitchTaskMode();
    },
    getStatus() {
      return {
        config: { ...config },
        faulted,
        autoDisabledReason,
        observerActive: Boolean(observer)
      };
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      try {
        unsubStorage?.();
      } catch {
      }
      unsubStorage = null;
      unbindRuntime();
    }
  };
}

// src/overlay/session_sync_bridge.js
import { getLang as getLang2, syncLangFromDashboard, t as tr9 } from "./i18n.js";
import { isHighRiskItem as isHighRiskItem3 } from "./renderers.js";
function createSessionSyncBridge(ctx) {
  const { state, transport } = ctx;
  const defaultConnectorName = normalizeConnectorName(transport.defaultConnectorName || "智枢") || "智枢";
  state.connectorNameDraft = defaultConnectorName;
  let homeDraftKey = null;
  let pendingHomeTicket = null;
  let pollTimer = null;
  let lastSilentSig = "";
  function effectiveConnectorName() {
    const cleaned = normalizeConnectorName(state.connectorName);
    if (cleaned && !isNonConnectorMenuText(cleaned)) return cleaned;
    return defaultConnectorName;
  }
  function setConnectorName(nextName) {
    const raw = normalizeConnectorName(nextName);
    const cleaned = isNonConnectorMenuText(raw) ? "" : raw;
    state.connectorName = cleaned;
    state.connectorNameDraft = cleaned || defaultConnectorName;
    if (typeof transport.setConnectorName === "function") {
      Promise.resolve(transport.setConnectorName(cleaned)).catch(() => {
      });
    } else if (transport.mode !== "extension") {
      try {
        localStorage.setItem("axon_web_bridge_connector_name", cleaned);
      } catch {
      }
    }
  }
  function setSkipWebConsent(enabled) {
    state.skipWebConsent = Boolean(enabled);
    if (state.skipWebConsent) state.handledFingerprints.clear();
    if (typeof transport.setSkipWebConsent === "function") {
      Promise.resolve(transport.setSkipWebConsent(state.skipWebConsent)).catch(() => {
      });
    } else if (transport.mode !== "extension") {
      try {
        localStorage.setItem("axon_web_bridge_skip_web_consent_v2", state.skipWebConsent ? "1" : "0");
      } catch {
      }
    }
    ctx.scanWebConsent();
  }
  function localExtensionVersion() {
    const fromTransport = String(transport.extensionVersion ?? "").trim();
    if (fromTransport) return fromTransport;
    try {
      const ext = globalThis.browser ?? globalThis.chrome;
      return String(ext?.runtime?.getManifest?.()?.version ?? "").trim();
    } catch {
      return "";
    }
  }
  function callCheckUpdate(force = false) {
    if (typeof transport.checkUpdate === "function") {
      return Promise.resolve(transport.checkUpdate(Boolean(force)));
    }
    return Promise.resolve(null);
  }
  function loadDismissedUpdateVersion() {
    if (typeof transport.getDismissedUpdateVersion === "function") {
      return Promise.resolve(transport.getDismissedUpdateVersion()).then((v) => String(v ?? "").trim()).catch(() => "");
    }
    const ext = globalThis.browser ?? globalThis.chrome;
    const area = ext?.storage?.local;
    if (area) {
      if (globalThis.browser?.storage?.local?.get) {
        return Promise.resolve(area.get(DISMISSED_UPDATE_KEY)).then((r) => String(r?.[DISMISSED_UPDATE_KEY] ?? "").trim()).catch(() => "");
      }
      return new Promise((resolve) => {
        try {
          area.get([DISMISSED_UPDATE_KEY], (r) => resolve(String(r?.[DISMISSED_UPDATE_KEY] ?? "").trim()));
        } catch {
          resolve("");
        }
      });
    }
    try {
      return Promise.resolve(String(localStorage.getItem(DISMISSED_UPDATE_KEY) || "").trim());
    } catch {
      return Promise.resolve("");
    }
  }
  function saveDismissedUpdateVersion(ver) {
    const cleaned = String(ver ?? "").trim();
    state.dismissedUpdateVersion = cleaned;
    if (typeof transport.setDismissedUpdateVersion === "function") {
      Promise.resolve(transport.setDismissedUpdateVersion(cleaned)).catch(() => {
      });
      return;
    }
    const ext = globalThis.browser ?? globalThis.chrome;
    const area = ext?.storage?.local;
    if (area) {
      try {
        area.set({ [DISMISSED_UPDATE_KEY]: cleaned });
      } catch {
      }
      return;
    }
    try {
      localStorage.setItem(DISMISSED_UPDATE_KEY, cleaned);
    } catch {
    }
  }
  function hasPendingUpdateBanner() {
    const info = state.updateInfo;
    if (!info || !info.hasUpdate || !info.latestVersion) return false;
    return info.latestVersion !== state.dismissedUpdateVersion;
  }
  async function checkForRepoUpdate({ force = false, quiet = true } = {}) {
    if (state.updateChecking) return state.updateInfo;
    state.updateChecking = true;
    if (!quiet) ctx.renderTop();
    try {
      const info = await callCheckUpdate(force);
      if (ctx.isDestroyed()) return null;
      if (info && typeof info === "object") {
        const curVer = String(info.currentVersion || localExtensionVersion() || "").trim();
        const latestVer = String(info.latestVersion || "").trim().replace(/^v/i, "");
        const hasUpdate = typeof info.hasUpdate === "boolean" ? info.hasUpdate : Boolean(curVer && latestVer && compareReleaseVersions(latestVer, curVer) > 0);
        state.updateInfo = {
          ...info,
          currentVersion: curVer,
          latestVersion: latestVer,
          latestTag: info.latestTag || (latestVer ? `v${latestVer}` : ""),
          hasUpdate,
          repoUrl: info.repoUrl || "",
          releaseUrl: info.releaseUrl || ""
        };
        if (!quiet) {
          if (info.ok === false) {
            ctx.showToast(info.error || tr9("overlay.updateCheckFailed"), "error");
          } else if (hasUpdate) {
            if (state.dismissedUpdateVersion === latestVer) {
              saveDismissedUpdateVersion("");
            }
            ctx.showToast(tr9("overlay.updateFound", { tag: state.updateInfo.latestTag }), "ok");
          } else {
            ctx.showToast(tr9("overlay.updateLatest"), "ok");
          }
        }
      } else if (!quiet) {
        ctx.showToast(tr9("overlay.updateUnsupported"), "info");
      }
      ctx.renderBottom();
      if (state.drawerTab === "settings") ctx.renderTop();
      return state.updateInfo;
    } finally {
      state.updateChecking = false;
      if (!ctx.isDestroyed() && state.drawerTab === "settings") ctx.renderTop();
    }
  }
  const firstUserTurn = () => document.querySelector("user-query, [data-message-author-role='user']");
  function bindSentHomeTicket(pathname) {
    const pending = pendingHomeTicket;
    if (!pending || isHomeUrlPath(pathname)) return;
    if (pending.expires && Date.now() > pending.expires || !/^\/(?:u\/\d+\/)?app\/[\w-]+$/.test(pathname) || pending.path && pending.path !== pathname) {
      pendingHomeTicket = null;
      return;
    }
    pending.path = pathname;
    pending.expires ??= Date.now() + 3e4;
    const first = firstUserTurn();
    const firstText = first?.textContent || "";
    if (!firstText.includes(pending.marker) && !extractTicketTokens(firstText).some((t) => t.toLowerCase() === pending.token.toLowerCase())) {
      return;
    }
    pendingHomeTicket = null;
    transport.chatTicket(pending.cid, pathname, pending.token).then(() => refreshAll(false, true)).catch(() => {
    });
  }
  async function fillCurrentChatTicket(pathname, cid, fallbackDraftToken = null, { headerMode = false } = {}) {
    const editor = findComposerEditor(document, ctx.getCachedPill() || null);
    if (!editor || !cid) throw new Error(tr9("overlay.errSelectConnAndEditor"));
    let key = pathname;
    let draftToken;
    let reply;
    if (isHomeUrlPath(pathname)) {
      homeDraftKey ??= "draft:" + crypto.randomUUID();
      key = homeDraftKey;
      draftToken = extractTicketTokens(getEditorPlainText(editor))[0] || fallbackDraftToken || void 0;
    } else {
      reply = await transport.chatTicket(cid, key, null, true);
      if (location.pathname !== pathname || ctx.isDestroyed()) throw new Error(tr9("overlay.errChatSwitched"));
      if (!reply.sessionToken) {
        const firstTurn = firstUserTurn();
        if (!firstTurn) throw new Error(tr9("overlay.errWaitHistory"));
        draftToken = extractTicketTokens(firstTurn.textContent || "")[0];
      }
    }
    if (!reply?.sessionToken) reply = await transport.chatTicket(cid, key, draftToken);
    if (ctx.isDestroyed() || location.pathname !== pathname || cid !== state.selectedConnectionId || !editor.isConnected || editor !== findComposerEditor(document, ctx.getCachedPill() || null)) {
      throw new Error(tr9("overlay.errChatOrEditorSwitched"));
    }
    ctx.fillChatTicketDraft(editor, reply.sessionToken, document, { headerMode });
    if (isHomeUrlPath(pathname)) {
      pendingHomeTicket = { cid, token: reply.sessionToken, marker: formatTicketMarker(reply.sessionToken) };
    }
    ctx.showToast(tr9("overlay.toastTokenFilled"), "ok");
    refreshAll(false, true);
  }
  function loadPathSet(key, targetSet, fallbackStorage = null) {
    try {
      const raw = globalThis.localStorage?.getItem(key) ?? fallbackStorage?.getItem?.(key);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (Array.isArray(parsed)) {
          for (const p of parsed) {
            if (typeof p === "string" && p.startsWith("/")) targetSet.add(p);
          }
        }
      }
    } catch {
    }
  }
  loadPathSet(ACTIVATED_PATHS_KEY, state.activatedChatPaths, globalThis.sessionStorage);
  loadPathSet(DEACTIVATED_PATHS_KEY, state.deactivatedChatPaths);
  for (const p of state.deactivatedChatPaths) {
    state.activatedChatPaths.delete(p);
  }
  function persistPathSet(key, targetSet, maxItems = 100) {
    try {
      const arr = [...targetSet].slice(-maxItems);
      globalThis.localStorage?.setItem(key, JSON.stringify(arr));
    } catch {
    }
  }
  function markChatPathActivated(pathname) {
    if (!pathname || isHomeUrlPath(pathname)) return;
    if (state.deactivatedChatPaths.delete(pathname)) {
      persistPathSet(DEACTIVATED_PATHS_KEY, state.deactivatedChatPaths);
    }
    if (!state.activatedChatPaths.has(pathname)) {
      state.activatedChatPaths.add(pathname);
      persistPathSet(ACTIVATED_PATHS_KEY, state.activatedChatPaths);
    }
  }
  function unmarkChatPathActivated(pathname) {
    if (!pathname) return;
    if (!isHomeUrlPath(pathname) && !state.deactivatedChatPaths.has(pathname)) {
      state.deactivatedChatPaths.add(pathname);
      persistPathSet(DEACTIVATED_PATHS_KEY, state.deactivatedChatPaths);
    }
    if (state.activatedChatPaths.delete(pathname)) {
      persistPathSet(ACTIVATED_PATHS_KEY, state.activatedChatPaths);
    }
  }
  function hasSentConnectorInChat(doc, targetName) {
    if (!doc?.querySelectorAll) return false;
    const turns = doc.querySelectorAll("user-query, [data-message-author-role='user']");
    if (!turns || turns.length === 0) return false;
    const wanted = String(targetName ?? "").trim().toLowerCase();
    for (const turn of turns) {
      const txt = String(turn?.textContent ?? "");
      if (!txt) continue;
      if (TICKET_MARKER.test(txt)) {
        TICKET_MARKER.lastIndex = 0;
        return true;
      }
      TICKET_MARKER.lastIndex = 0;
      if (wanted && txt.toLowerCase().includes(wanted)) return true;
    }
    return false;
  }
  function currentChatSession(dash = state.dashboard) {
    const cid = state.selectedConnectionId || dash?.connections?.[0]?.id || "";
    const curPath = location.pathname || "/";
    if (!cid || isHomeUrlPath(curPath)) return null;
    const list = Array.isArray(dash?.chatSessions) ? dash.chatSessions : [];
    return list.find((s) => s.cid === cid && s.path === curPath) || null;
  }
  function isConnectorActiveNow() {
    if (state.connectorDraftActive) return true;
    const curPath = location.pathname || "/";
    if (!isHomeUrlPath(curPath)) {
      if (state.activatedChatPaths.has(curPath)) return true;
      if (!state.deactivatedChatPaths.has(curPath)) {
        if (currentChatSession()) return true;
        if (hasSentConnectorInChat(document, effectiveConnectorName())) {
          return true;
        }
      }
    }
    return false;
  }
  function commitPendingDraftActivation() {
    if (!state.connectorDraftActive) return;
    const curPath = location.pathname || "/";
    if (isHomeUrlPath(curPath)) {
      state.pendingHomeActivatedAt = Date.now();
    } else {
      markChatPathActivated(curPath);
    }
  }
  function syncConnectorActiveState(triggerRender = true) {
    const prev = isConnectorActiveNow();
    const editor = findComposerEditor(document, ctx.getCachedPill() || null);
    const inDraft = Boolean(editor && hasConnectorMentionInEditor(editor, effectiveConnectorName()));
    state.connectorDraftActive = inDraft;
    if (inDraft && isHomeUrlPath(location.pathname || "/")) {
      state.pendingHomeActivatedAt = Date.now();
    }
    const next = isConnectorActiveNow();
    if (!prev && next && inDraft) {
      ctx.triggerActivateMorph();
    }
    if (triggerRender && next !== prev) {
      ctx.renderBottom();
    }
    return next;
  }
  function triggerDeactivateConnector() {
    const targetName = effectiveConnectorName();
    const curPath = location.pathname || "/";
    const res = deactivateGeminiConnector({
      doc: document,
      pillEl: ctx.getCachedPill() || findComposerPill(document)?.pill || null,
      targetName
    });
    state.connectorDraftActive = false;
    state.pendingHomeActivatedAt = 0;
    pendingHomeTicket = null;
    unmarkChatPathActivated(curPath);
    state.connectorPicker = null;
    ctx.showToast(
      res.removedFromEditor ? tr9("overlay.toastDeactivatedRemoved", { name: targetName }) : tr9("overlay.toastDeactivated", { name: targetName }),
      "info"
    );
    ctx.renderAll();
    return res;
  }
  async function triggerActivateConnector(overrideName = "") {
    if (state.activatingConnector) return { status: "busy" };
    const targetName = normalizeConnectorName(overrideName) || effectiveConnectorName();
    state.activatingConnector = true;
    const activationPath = location.pathname;
    const activationCid = state.selectedConnectionId;
    state.connectorPicker = null;
    ctx.renderBottom();
    ctx.renderTop();
    try {
      const shouldFillTicket = Boolean(state.dashboard?.capabilities?.sessionTickets && transport.chatTicket);
      let ticketFilledInHook = false;
      const res = await activateGeminiConnector({
        doc: document,
        pillEl: ctx.getCachedPill() || findComposerPill(document)?.pill || null,
        targetName,
        beforeRestore: shouldFillTicket ? async ({ stashedDraft }) => {
          if (ctx.isDestroyed() || location.pathname !== activationPath || state.selectedConnectionId !== activationCid) return;
          const stashedToken = stashedDraft ? extractTicketTokens(stashedDraft)[0] || null : null;
          await fillCurrentChatTicket(activationPath, activationCid, stashedToken, { headerMode: true });
          ticketFilledInHook = true;
        } : null
      });
      if (ctx.isDestroyed() || location.pathname !== activationPath || state.selectedConnectionId !== activationCid) return res;
      if (res.status === "activated" || res.status === "already_active") {
        if (res.autoDetected && res.name) {
          setConnectorName(res.name);
        }
        const wasActivated = isConnectorActiveNow();
        state.connectorDraftActive = true;
        const curPath = location.pathname || "/";
        if (isHomeUrlPath(curPath)) {
          state.pendingHomeActivatedAt = Date.now();
        }
        if (!wasActivated || res.status === "activated") {
          ctx.triggerActivateMorph();
        }
        if (shouldFillTicket && !ticketFilledInHook) {
          await fillCurrentChatTicket(activationPath, activationCid);
        } else if (ticketFilledInHook) {
        } else if (res.status === "already_active") {
          ctx.showToast(tr9("overlay.toastAlreadyAttached", { name: res.name }), "ok");
        } else if (res.autoDetected) {
          ctx.showToast(tr9("overlay.toastAutoDetected", { name: res.name }), "ok");
        } else {
          ctx.showToast(tr9("overlay.toastActivated", { name: res.name }), "ok");
        }
      } else if (res.status === "needs_choice") {
        state.connectorPicker = {
          candidates: res.candidates || [],
          draft: effectiveConnectorName(),
          error: ""
        };
        ctx.showToast(tr9("overlay.toastMultipleConns"), "info");
      } else if (res.status === "no_editor") {
        ctx.showToast(tr9("overlay.toastNoEditor"), "error");
      } else if (res.status === "menu_timeout") {
        ctx.showToast(tr9("overlay.toastNoMentionMenu"), "error");
      } else {
        state.connectorPicker = {
          candidates: [],
          draft: effectiveConnectorName(),
          error: tr9("overlay.errConnNotInMenu", { name: targetName })
        };
      }
      return res;
    } catch (caught) {
      const err = (
        /** @type {Error & { message?: string }} */
        caught
      );
      if (!ctx.isDestroyed()) ctx.showToast(err?.message || tr9("overlay.toastActivateFailed"), "error");
      return { status: "error", message: err?.message || "" };
    } finally {
      if (ctx.isDestroyed()) return;
      state.activatingConnector = false;
      ctx.renderAll();
    }
  }
  async function submitSessionMode(mode) {
    const dash = state.dashboard;
    const cid = state.selectedConnectionId || dash?.connections?.[0]?.id || "";
    const curPath = location.pathname || "/";
    if (!cid || isHomeUrlPath(curPath) || state.sessionModeSaving || typeof transport.setSessionMode !== "function") {
      return;
    }
    state.sessionModeSaving = true;
    ctx.renderTop();
    try {
      await transport.setSessionMode(cid, curPath, mode);
      const modeOpt = SESSION_MODE_OPTIONS.find((o) => o.value === mode);
      const label = modeOpt ? tr9(modeOpt.labelKey) : mode;
      ctx.showToast(tr9("overlay.toastSessionModeSet", { label }), "ok");
      await refreshAll(false, true);
    } catch (caught) {
      const error = (
        /** @type {Error & { message?: string }} */
        caught
      );
      ctx.showToast(error?.message || tr9("overlay.errSessionModeFailed"), "error");
    } finally {
      state.sessionModeSaving = false;
      ctx.renderAll();
    }
  }
  function ensureRunningPoll() {
    const hasRunning = Boolean(ctx.getLegacyRunningApproval());
    if (hasRunning && !pollTimer) {
      pollTimer = setInterval(async () => {
        await refreshAll(false, true);
        if (!ctx.getLegacyRunningApproval()) {
          if (pollTimer) clearInterval(pollTimer);
          pollTimer = null;
        }
      }, 1200);
    } else if (!hasRunning && pollTimer) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }
  async function refreshAll(resetDraft = false, silent = false) {
    if (state.loading && silent) return;
    state.loading = true;
    try {
      const dash = await transport.getDashboard();
      state.dashboard = dash;
      if (dash?.uiLanguage) syncLangFromDashboard(dash.uiLanguage);
      state.transportError = null;
      const hasDashSummary = Object.prototype.hasOwnProperty.call(dash ?? {}, "lastToolCall") || Array.isArray(dash?.activeCalls);
      const needApprovals = !silent || (dash?.pendingCount ?? 0) > 0 || state.approvals.some((a) => a.status === "pending" || a.status === "running");
      const needActivity = !silent || state.drawerTab === "records" || !hasDashSummary;
      const [appRes, actRes] = await Promise.all([
        needApprovals && typeof transport.listApprovals === "function" ? transport.listApprovals().catch(() => ({ items: [] })) : Promise.resolve(null),
        needActivity && typeof transport.listActivity === "function" ? transport.listActivity(null).catch(() => ({ items: [], nextCursor: null })) : Promise.resolve(null)
      ]);
      const prevPending = ctx.activeApprovals().length;
      if (appRes) {
        state.approvals = appRes.items ?? [];
      } else if ((dash?.pendingCount ?? 0) === 0) {
        state.approvals = [];
      }
      if (ctx.activeApprovals().length > prevPending) state.cardMinimized = false;
      if (hasDashSummary) {
        const lt = ctx.isCurrentSessionItem(dash?.lastToolCall) ? dash?.lastToolCall : null;
        if (!state.lastToolCallSeeded) {
          if (lt?.id) state.seenToolCallIds.add(lt.id);
          state.lastToolCallSeeded = true;
        } else if (lt?.id && !state.seenToolCallIds.has(lt.id)) {
          state.seenToolCallIds.add(lt.id);
          if (lt.action !== "policy.save" && lt.action !== "policy_save") {
            const ageMs = lt.createdAt ? Date.now() - Date.parse(lt.createdAt) : 0;
            if (!Number.isFinite(ageMs) || ageMs < 2e4) {
              const callRisk = lt.status === "denied" || lt.status === "failed" || isHighRiskItem3(lt) ? "high" : "normal";
              ctx.triggerRecentMcpGlow(lt.action, callRisk, 5600, lt.summary || "", lt.sessionPath);
            }
          }
        }
      }
      if (actRes) {
        const freshActs = actRes.items ?? [];
        if (!state.activitySeeded) {
          for (const x of freshActs) state.seenActivityIds.add(x.id);
          state.activitySeeded = true;
        } else {
          let newestFresh = null;
          for (const x of freshActs) {
            if (!state.seenActivityIds.has(x.id)) {
              state.seenActivityIds.add(x.id);
              if (!newestFresh && ctx.isCurrentSessionItem(x)) newestFresh = x;
            }
          }
          if (!hasDashSummary && newestFresh && newestFresh.action !== "policy.save" && newestFresh.action !== "policy_save") {
            const ageMs = newestFresh.createdAt ? Date.now() - Date.parse(newestFresh.createdAt) : 0;
            if (!Number.isFinite(ageMs) || ageMs < 2e4) {
              const callRisk = newestFresh.status === "denied" || newestFresh.status === "failed" || isHighRiskItem3(newestFresh) ? "high" : "normal";
              ctx.triggerRecentMcpGlow(newestFresh.action, callRisk, 5600, newestFresh.summary || "", newestFresh.sessionPath);
            }
          }
        }
        if (silent && state.activities.length > freshActs.length && state.drawerTab === "records") {
          const seen = new Set(freshActs.map((x) => x.id));
          state.activities = [...freshActs, ...state.activities.filter((x) => !seen.has(x.id))];
        } else {
          state.activities = freshActs;
          state.activityNextCursor = actRes.nextCursor ?? null;
        }
      }
      if (ctx.isDestroyed()) return;
      ctx.syncPolicySelection(resetDraft);
      ensureRunningPoll();
    } catch (caught) {
      const error = (
        /** @type {Error & { message?: string }} */
        caught
      );
      if (ctx.isDestroyed()) return;
      state.transportError = error?.message || tr9("overlay.errNotConnected");
      state.dashboard = null;
      state.approvals = [];
      state.activities = [];
      state.activityNextCursor = null;
    } finally {
      state.loading = false;
      if (!ctx.isDestroyed()) {
        const nextSig = JSON.stringify({
          path: location.pathname || "/",
          lang: getLang2(),
          err: state.transportError,
          st: state.dashboard?.service?.state,
          enf: state.dashboard?.enforcement,
          proj: state.selectedProjectId,
          projs: (state.dashboard?.projects ?? []).map((p) => `${p.id}:${p.isDefault ? 1 : 0}`),
          wsAdd: Boolean(state.dashboard?.capabilities?.workspaceAdd),
          pathReveal: Boolean(state.dashboard?.capabilities?.pathReveal),
          rev: state.policyRevision,
          conns: state.dashboard?.connections?.length ?? 0,
          activeCalls: (state.dashboard?.activeCalls ?? []).map((c) => [c?.id || c?.action || c?.tool, c?.sessionPath]),
          lastTool: state.dashboard?.lastToolCall ? [state.dashboard.lastToolCall.id, state.dashboard.lastToolCall.status, state.dashboard.lastToolCall.sessionPath] : null,
          apps: state.approvals.map((a) => `${a.id}:${a.status}`),
          notes: (state.dashboard?.ownerNotes ?? []).map((n) => [n.id, n.status, n.from]),
          acts: state.activities.slice(0, 8).map((a) => `${a.id}:${a.status}`)
        });
        if (!silent || nextSig !== lastSilentSig) {
          lastSilentSig = nextSig;
          if (silent && state.workspaceAddForm) {
            ctx.renderBottom();
          } else if (silent && ctx.isTypingInNoteInput() && ctx.activeApprovals().length === 0 && state.detectedConsentCards.length === 0) {
            ctx.renderBottom();
            ctx.renderTop();
          } else {
            ctx.renderAll();
          }
        }
        ctx.scanRevealablePaths();
      }
    }
  }
  function clearPendingHomeTicket() {
    pendingHomeTicket = null;
  }
  function resetHomeDraftKey() {
    homeDraftKey = null;
  }
  function cleanupTimers() {
    if (pollTimer) {
      clearInterval(pollTimer);
      pollTimer = null;
    }
  }
  return {
    defaultConnectorName,
    effectiveConnectorName,
    setConnectorName,
    setSkipWebConsent,
    localExtensionVersion,
    loadDismissedUpdateVersion,
    saveDismissedUpdateVersion,
    hasPendingUpdateBanner,
    checkForRepoUpdate,
    bindSentHomeTicket,
    fillCurrentChatTicket,
    markChatPathActivated,
    unmarkChatPathActivated,
    currentChatSession,
    isConnectorActiveNow,
    commitPendingDraftActivation,
    syncConnectorActiveState,
    triggerDeactivateConnector,
    triggerActivateConnector,
    submitSessionMode,
    ensureRunningPoll,
    refreshAll,
    clearPendingHomeTicket,
    resetHomeDraftKey,
    cleanupTimers
  };
}

// src/overlay/workflow_cards.js
import { getLang as getLang3 } from "./i18n.js";
import { el as el6 } from "./renderers.js";
var MAX_PROGRESS_STEPS = 12;
var MAX_CUSTOM_TEXT_LEN = 1e3;
var VALID_STEP_STATUSES = /* @__PURE__ */ new Set(["pending", "in_progress", "done", "skipped", "failed"]);
var WORKFLOW_CARD_CSS = `
.axon-wf-card{width:100%;max-width:460px;margin:0 auto;border-radius:14px;border:1px solid rgba(148,163,184,.24);background:rgba(18,22,30,.94);color:#eef2f7;box-shadow:0 10px 28px rgba(0,0,0,.32);padding:10px 12px;font-family:system-ui,-apple-system,sans-serif;font-size:12.5px;line-height:1.45;box-sizing:border-box;pointer-events:auto;}
.gb-root[data-theme="light"] .axon-wf-card{background:rgba(255,255,255,.96);color:#172033;border-color:rgba(15,23,42,.14);box-shadow:0 8px 24px rgba(15,23,42,.12);}
.axon-wf-head{display:flex;align-items:center;justify-content:space-between;gap:8px;}
.axon-wf-title-wrap{display:flex;align-items:center;gap:6px;min-width:0;flex:1;}
.axon-wf-title{font-weight:600;font-size:12.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
.axon-wf-badge{display:inline-flex;align-items:center;padding:1px 7px;border-radius:999px;font-size:10.5px;font-weight:600;background:rgba(59,130,246,.18);color:#93c5fd;border:1px solid rgba(59,130,246,.32);white-space:nowrap;}
.gb-root[data-theme="light"] .axon-wf-badge{background:rgba(37,99,235,.1);color:#1d4ed8;border-color:rgba(37,99,235,.22);}
.axon-wf-non-approval{background:rgba(16,185,129,.16);color:#6ee7b7;border-color:rgba(16,185,129,.34);}
.gb-root[data-theme="light"] .axon-wf-non-approval{background:rgba(5,150,105,.1);color:#047857;border-color:rgba(5,150,105,.24);}
.axon-wf-toggle{border:1px solid rgba(148,163,184,.28);background:transparent;color:inherit;border-radius:7px;padding:2px 8px;font-size:11px;cursor:pointer;}
.axon-wf-focus{margin-top:4px;font-size:11.5px;opacity:.82;}
.axon-wf-steps{list-style:none;margin:8px 0 0;padding:0;display:flex;flex-direction:column;gap:4px;}
.axon-wf-step{display:flex;align-items:center;gap:7px;font-size:12px;}
.axon-wf-dot{width:8px;height:8px;border-radius:50%;flex:0 0 8px;background:#64748b;}
.axon-wf-step[data-status="in_progress"] .axon-wf-dot{background:#3b82f6;box-shadow:0 0 0 3px rgba(59,130,246,.22);}
.axon-wf-step[data-status="done"] .axon-wf-dot{background:#10b981;}
.axon-wf-step[data-status="failed"] .axon-wf-dot{background:#ef4444;}
.axon-wf-step[data-status="skipped"] .axon-wf-dot{background:#94a3b8;opacity:.55;}
.axon-wf-step[data-status="done"] .axon-wf-step-title{opacity:.78;}
.axon-wf-question{margin:7px 0 8px;font-size:12.5px;font-weight:500;}
.axon-wf-options{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:8px;}
.axon-wf-opt{border:1px solid rgba(148,163,184,.3);background:rgba(148,163,184,.08);color:inherit;border-radius:8px;padding:5px 10px;font-size:12px;cursor:pointer;text-align:left;transition:border-color .12s ease,background-color .12s ease;}
.axon-wf-opt[aria-pressed="true"]{border-color:#3b82f6;background:rgba(59,130,246,.22);color:#eff6ff;}
.gb-root[data-theme="light"] .axon-wf-opt[aria-pressed="true"]{background:rgba(37,99,235,.14);color:#1e3a8a;}
.axon-wf-opt:disabled,.axon-wf-btn:disabled{opacity:.52;cursor:not-allowed;}
.axon-wf-custom{width:100%;box-sizing:border-box;border-radius:8px;border:1px solid rgba(148,163,184,.3);background:rgba(15,23,42,.35);color:inherit;padding:6px 8px;font-size:12px;margin-bottom:8px;}
.gb-root[data-theme="light"] .axon-wf-custom{background:#f8fafc;}
.axon-wf-actions{display:flex;align-items:center;justify-content:flex-end;gap:6px;}
.axon-wf-btn{border:1px solid rgba(148,163,184,.3);background:transparent;color:inherit;border-radius:8px;padding:5px 11px;font-size:12px;font-weight:500;cursor:pointer;}
.axon-wf-btn-primary{border-color:#2563eb;background:#2563eb;color:#fff;}
.axon-wf-err{margin-top:5px;font-size:11.5px;color:#f87171;}
`;
function normalizeStepStatus(raw) {
  const s = String(raw ?? "").trim().toLowerCase();
  if (VALID_STEP_STATUSES.has(s)) {
    return (
      /** @type {"pending" | "in_progress" | "done" | "skipped" | "failed"} */
      s
    );
  }
  if (s === "running" || s === "active") return "in_progress";
  if (s === "completed" || s === "complete" || s === "ok") return "done";
  return "pending";
}
function mergeProgressBySeq(current, rawIncoming) {
  if (!rawIncoming || typeof rawIncoming !== "object" || Array.isArray(rawIncoming)) {
    return current;
  }
  const inc = (
    /** @type {Record<string, unknown>} */
    rawIncoming
  );
  const hasSeq = inc.seq !== void 0 && inc.seq !== null && Number.isFinite(Number(inc.seq));
  const incomingSeq = hasSeq ? Math.floor(Number(inc.seq)) : current ? current.seq : 0;
  if (current && incomingSeq < current.seq) {
    return current;
  }
  if (inc.cleared === true || inc.active === false) {
    return null;
  }
  const steps = [];
  if (Array.isArray(inc.steps)) {
    for (const item of inc.steps) {
      if (steps.length >= MAX_PROGRESS_STEPS) break;
      if (!item || typeof item !== "object") continue;
      const rec = (
        /** @type {Record<string, unknown>} */
        item
      );
      const title2 = typeof rec.title === "string" ? rec.title.trim().slice(0, 140) : "";
      if (!title2) continue;
      steps.push({ title: title2, status: normalizeStepStatus(rec.status) });
    }
  }
  const title = typeof inc.title === "string" ? inc.title.trim().slice(0, 120) : current?.title ?? "";
  const focus = typeof inc.focus === "string" ? inc.focus.trim().slice(0, 180) : current?.focus ?? "";
  if (steps.length === 0 && !title && !focus) {
    return null;
  }
  return {
    id: typeof inc.id === "string" ? inc.id.trim() : current?.id,
    seq: incomingSeq,
    title,
    focus,
    steps: steps.length > 0 ? steps : current?.steps ?? [],
    active: true,
    updatedAt: typeof inc.updatedAt === "string" ? inc.updatedAt : void 0
  };
}
function normalizeChoicePrompt(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = (
    /** @type {Record<string, unknown>} */
    raw
  );
  const rawId = obj.choiceId ?? obj.choice_id ?? obj.id;
  if (typeof rawId !== "string" || !rawId.trim()) return null;
  const choiceId = rawId.trim();
  const status = String(obj.status ?? "pending").trim().toLowerCase();
  if (status !== "pending") return null;
  const rawVersion = obj.version ?? 0;
  const version = Number.isInteger(Number(rawVersion)) && Number(rawVersion) >= 0 ? Number(rawVersion) : 0;
  let question = typeof obj.question === "string" ? obj.question.trim() : "";
  let multiSelect = Boolean(obj.multiSelect ?? obj.multi_select);
  let rawOptions = Array.isArray(obj.options) ? obj.options : [];
  if (rawOptions.length === 0 && Array.isArray(obj.questions) && obj.questions.length > 0) {
    const firstQ = (
      /** @type {Record<string, unknown>} */
      obj.questions[0] ?? {}
    );
    if (!question && typeof firstQ.question === "string") question = firstQ.question.trim();
    if (!multiSelect) multiSelect = Boolean(firstQ.multiSelect ?? firstQ.multi_select);
    if (Array.isArray(firstQ.options)) rawOptions = firstQ.options;
  }
  const options = [];
  const seen = /* @__PURE__ */ new Set();
  for (const opt of rawOptions) {
    if (options.length >= 16) break;
    if (typeof opt === "string") {
      const val = opt.trim().slice(0, 240);
      if (!val || seen.has(val)) continue;
      seen.add(val);
      options.push({ value: val, label: val });
    } else if (opt && typeof opt === "object") {
      const rec = (
        /** @type {Record<string, unknown>} */
        opt
      );
      const val = String(rec.value ?? rec.id ?? rec.label ?? "").trim().slice(0, 240);
      const label = String(rec.label ?? rec.value ?? "").trim().slice(0, 240);
      if (!val || !label || seen.has(val)) continue;
      seen.add(val);
      const desc = typeof rec.description === "string" ? rec.description.trim().slice(0, 200) : void 0;
      options.push({ value: val, label, ...desc ? { description: desc } : {} });
    }
  }
  const title = typeof obj.title === "string" ? obj.title.trim().slice(0, 120) : "";
  const allowCustom = obj.allowCustom !== false && obj.allow_custom !== false;
  if (!question && !title && options.length === 0) return null;
  return {
    choiceId,
    version,
    title,
    question: question || title,
    options,
    multiSelect,
    allowCustom,
    status: "pending",
    createdAt: typeof obj.createdAt === "string" ? obj.createdAt : void 0
  };
}
function createWorkflowCardsController(ctx) {
  const ac = new AbortController();
  let destroyed = false;
  let polling = false;
  let progressCollapsed = false;
  let progress = null;
  let choices = [];
  const selectedByKey = /* @__PURE__ */ new Map();
  const customByKey = /* @__PURE__ */ new Map();
  const errorByKey = /* @__PURE__ */ new Map();
  const inFlightKeys = /* @__PURE__ */ new Set();
  const completedKeys = /* @__PURE__ */ new Set();
  const choiceKey = (choiceId, version) => `${choiceId}:${version}`;
  const isStrictlyTrusted = (ev) => {
    if (!ev || ev.isTrusted === false) return false;
    return ctx.isTrustedClick(ev);
  };
  function applyWorkflowSnapshot(snapshot) {
    if (destroyed) return;
    try {
      if (!snapshot || typeof snapshot !== "object") return;
      const snap = (
        /** @type {Record<string, unknown>} */
        snapshot
      );
      let changed = false;
      if (Object.prototype.hasOwnProperty.call(snap, "progress")) {
        const nextProg = snap.progress === null ? null : mergeProgressBySeq(progress, snap.progress);
        if (JSON.stringify(nextProg) !== JSON.stringify(progress)) {
          progress = nextProg;
          changed = true;
        }
      }
      if (Array.isArray(snap.choices)) {
        const nextChoices = [];
        for (const item of snap.choices) {
          const norm = normalizeChoicePrompt(item);
          if (!norm) continue;
          if (completedKeys.has(choiceKey(norm.choiceId, norm.version))) continue;
          nextChoices.push(norm);
        }
        if (JSON.stringify(nextChoices) !== JSON.stringify(choices)) {
          choices = nextChoices;
          changed = true;
        }
      } else if (snap.choice && typeof snap.choice === "object") {
        const norm = normalizeChoicePrompt(snap.choice);
        const nextChoices = norm && !completedKeys.has(choiceKey(norm.choiceId, norm.version)) ? [norm] : [];
        if (JSON.stringify(nextChoices) !== JSON.stringify(choices)) {
          choices = nextChoices;
          changed = true;
        }
      }
      if (changed && !destroyed) {
        ctx.renderTop();
      }
    } catch {
    }
  }
  async function pollWorkflowState() {
    if (destroyed || polling || typeof ctx.transport?.getWorkflowState !== "function") return;
    polling = true;
    try {
      const snapshot = await ctx.transport.getWorkflowState();
      if (!destroyed && !ac.signal.aborted) {
        applyWorkflowSnapshot(snapshot);
      }
    } catch {
    } finally {
      polling = false;
    }
  }
  async function submitChoice(prompt) {
    const key = choiceKey(prompt.choiceId, prompt.version);
    if (destroyed || inFlightKeys.has(key) || completedKeys.has(key)) return;
    if (typeof ctx.transport?.answerWorkflowChoice !== "function") return;
    const selectedValues = [...selectedByKey.get(key) ?? []];
    const customText = String(customByKey.get(key) ?? "").trim().slice(0, MAX_CUSTOM_TEXT_LEN);
    const en = getLang3() === "en";
    if (selectedValues.length === 0 && !customText) {
      errorByKey.set(key, en ? "Select an option or enter text." : "请先选择一项或输入说明。");
      ctx.renderTop();
      return;
    }
    inFlightKeys.add(key);
    errorByKey.delete(key);
    ctx.renderTop();
    try {
      await ctx.transport.answerWorkflowChoice({
        choiceId: prompt.choiceId,
        version: prompt.version,
        selectedValues,
        ...customText ? { customText } : {}
      });
      if (destroyed) return;
      completedKeys.add(key);
      choices = choices.filter((c) => choiceKey(c.choiceId, c.version) !== key);
      selectedByKey.delete(key);
      customByKey.delete(key);
      errorByKey.delete(key);
      ctx.showToast?.(en ? "Preference submitted" : "已提交偏好选择", "ok");
    } catch (caught) {
      if (destroyed) return;
      const err = (
        /** @type {{ message?: string }} */
        caught ?? {}
      );
      errorByKey.set(key, err.message || (en ? "Submit failed" : "提交失败，请重试"));
    } finally {
      inFlightKeys.delete(key);
      if (!destroyed) ctx.renderTop();
    }
  }
  async function cancelChoice(prompt) {
    const key = choiceKey(prompt.choiceId, prompt.version);
    if (destroyed || inFlightKeys.has(key) || completedKeys.has(key)) return;
    if (typeof ctx.transport?.cancelWorkflowChoice !== "function") return;
    const en = getLang3() === "en";
    inFlightKeys.add(key);
    errorByKey.delete(key);
    ctx.renderTop();
    try {
      await ctx.transport.cancelWorkflowChoice(prompt.choiceId);
      if (destroyed) return;
      completedKeys.add(key);
      choices = choices.filter((c) => choiceKey(c.choiceId, c.version) !== key);
      selectedByKey.delete(key);
      customByKey.delete(key);
      errorByKey.delete(key);
    } catch (caught) {
      if (destroyed) return;
      const err = (
        /** @type {{ message?: string }} */
        caught ?? {}
      );
      errorByKey.set(key, err.message || (en ? "Cancel failed" : "取消失败"));
    } finally {
      inFlightKeys.delete(key);
      if (!destroyed) ctx.renderTop();
    }
  }
  function renderProgressCard() {
    if (!progress || !progress.active) return null;
    const en = getLang3() === "en";
    const doneCount = progress.steps.filter((s) => s.status === "done").length;
    const totalCount = progress.steps.length;
    const card = el6("section", {
      class: "axon-wf-card axon-wf-progress",
      "data-axon-workflow-progress": "1",
      "data-seq": String(progress.seq)
    });
    const toggleBtn = el6("button", {
      type: "button",
      class: "axon-wf-toggle",
      "data-axon-wf-action": "toggle-progress",
      "aria-expanded": String(!progressCollapsed),
      text: progressCollapsed ? en ? "Expand" : "展开" : en ? "Collapse" : "收起"
    });
    toggleBtn.addEventListener(
      "click",
      (ev) => {
        if (!isStrictlyTrusted(ev)) return;
        ev.stopPropagation?.();
        progressCollapsed = !progressCollapsed;
        ctx.renderTop();
      },
      { signal: ac.signal }
    );
    const head = el6("div", { class: "axon-wf-head" }, [
      el6("div", { class: "axon-wf-title-wrap" }, [
        el6("span", { class: "axon-wf-title", text: progress.title || (en ? "Task Progress" : "实时进度") }),
        totalCount > 0 ? el6("span", { class: "axon-wf-badge", text: `${doneCount}/${totalCount}` }) : null
      ]),
      toggleBtn
    ]);
    card.append(head);
    if (progress.focus) {
      card.append(el6("div", { class: "axon-wf-focus", text: progress.focus }));
    }
    if (!progressCollapsed && totalCount > 0) {
      const list = el6("ul", { class: "axon-wf-steps" });
      for (const step of progress.steps) {
        list.append(
          el6("li", { class: "axon-wf-step", "data-status": step.status }, [
            el6("span", { class: "axon-wf-dot", "aria-hidden": "true" }),
            el6("span", { class: "axon-wf-step-title", text: step.title })
          ])
        );
      }
      card.append(list);
    }
    return card;
  }
  function renderChoiceCard(prompt) {
    const en = getLang3() === "en";
    const key = choiceKey(prompt.choiceId, prompt.version);
    const busy = inFlightKeys.has(key);
    const selected = selectedByKey.get(key) ?? /* @__PURE__ */ new Set();
    const customDraft = customByKey.get(key) ?? "";
    const errText = errorByKey.get(key) ?? "";
    const card = el6("section", {
      class: "axon-wf-card axon-wf-choice",
      "data-axon-workflow-choice": prompt.choiceId,
      "data-choice-version": String(prompt.version)
    });
    card.append(
      el6("div", { class: "axon-wf-head" }, [
        el6("div", { class: "axon-wf-title-wrap" }, [
          el6("span", {
            class: "axon-wf-badge axon-wf-non-approval",
            "data-axon-non-approval-badge": "1",
            text: en ? "Preference Only · Not Approval" : "非审批 · 仅偏好选择"
          }),
          prompt.title ? el6("span", { class: "axon-wf-title", text: prompt.title }) : null
        ])
      ])
    );
    if (prompt.question) {
      card.append(el6("div", { class: "axon-wf-question", text: prompt.question }));
    }
    if (prompt.options.length > 0) {
      const optBox = el6("div", { class: "axon-wf-options" });
      for (const opt of prompt.options) {
        const isSelected = selected.has(opt.value);
        const optBtn = el6("button", {
          type: "button",
          class: "axon-wf-opt",
          "data-axon-wf-option": opt.value,
          "aria-pressed": String(isSelected),
          text: opt.label
        });
        optBtn.disabled = busy;
        optBtn.addEventListener(
          "click",
          (ev) => {
            if (!isStrictlyTrusted(ev) || inFlightKeys.has(key)) return;
            ev.stopPropagation?.();
            const cur = new Set(selectedByKey.get(key) ?? []);
            if (prompt.multiSelect) {
              if (cur.has(opt.value)) cur.delete(opt.value);
              else cur.add(opt.value);
            } else {
              cur.clear();
              cur.add(opt.value);
            }
            selectedByKey.set(key, cur);
            errorByKey.delete(key);
            ctx.renderTop();
          },
          { signal: ac.signal }
        );
        optBox.append(optBtn);
      }
      card.append(optBox);
    }
    if (prompt.allowCustom) {
      const input = (
        /** @type {HTMLInputElement} */
        el6("input", {
          type: "text",
          class: "axon-wf-custom",
          "data-field": `wf_custom_${prompt.choiceId.replace(/[^a-zA-Z0-9_-]/g, "")}`,
          placeholder: en ? "Optional custom preference..." : "可选自定义补充说明…",
          maxlength: String(MAX_CUSTOM_TEXT_LEN)
        })
      );
      input.value = customDraft;
      input.disabled = busy;
      input.addEventListener(
        "input",
        () => {
          customByKey.set(key, input.value);
          errorByKey.delete(key);
        },
        { signal: ac.signal }
      );
      card.append(input);
    }
    const cancelBtn = (
      /** @type {HTMLButtonElement} */
      el6("button", {
        type: "button",
        class: "axon-wf-btn",
        "data-axon-wf-action": "cancel-choice",
        text: en ? "Dismiss" : "取消"
      })
    );
    cancelBtn.disabled = busy;
    cancelBtn.addEventListener(
      "click",
      (ev) => {
        if (!isStrictlyTrusted(ev)) return;
        ev.stopPropagation?.();
        cancelChoice(prompt);
      },
      { signal: ac.signal }
    );
    const submitBtn = (
      /** @type {HTMLButtonElement} */
      el6("button", {
        type: "button",
        class: "axon-wf-btn axon-wf-btn-primary",
        "data-axon-wf-action": "submit-choice",
        text: busy ? en ? "Submitting..." : "提交中…" : en ? "Confirm Choice" : "确认选择"
      })
    );
    submitBtn.disabled = busy;
    submitBtn.addEventListener(
      "click",
      (ev) => {
        if (!isStrictlyTrusted(ev)) return;
        ev.stopPropagation?.();
        submitChoice(prompt);
      },
      { signal: ac.signal }
    );
    card.append(el6("div", { class: "axon-wf-actions" }, [cancelBtn, submitBtn]));
    if (errText) {
      card.append(el6("div", { class: "axon-wf-err", text: errText }));
    }
    return card;
  }
  function renderCards() {
    if (destroyed) return [];
    try {
      const nodes = [];
      const progNode = renderProgressCard();
      if (progNode) nodes.push(progNode);
      for (const ch of choices) {
        nodes.push(renderChoiceCard(ch));
      }
      return nodes;
    } catch {
      return [];
    }
  }
  function destroy() {
    if (destroyed) return;
    destroyed = true;
    try {
      ac.abort();
    } catch {
    }
    inFlightKeys.clear();
    selectedByKey.clear();
    customByKey.clear();
    errorByKey.clear();
    progress = null;
    choices = [];
  }
  return {
    pollWorkflowState,
    applyWorkflowSnapshot,
    renderCards,
    destroy
  };
}

// src/overlay/entry.js
var OVERLAY_CSS = overlay_default.replace(/\r\n/g, "\n");
function mountAxonOverlay({
  transport,
  theme = "dark",
  shadowMode = "closed",
  createWorkflowCards = createWorkflowCardsController,
  createProjectDock = createProjectDockController
}) {
  const isTrustedClick = (event) => transport?.mode !== "extension" || event?.isTrusted === true;
  const effectiveShadowMode = transport?.mode === "extension" ? "closed" : shadowMode;
  const bus = createOverlayBus();
  const state = createOverlayState(theme);
  let destroyed = false;
  let islandHovered = false;
  let toastTimer = null;
  let countdownTimer = null;
  let updateCheckTimer = null;
  let islandHoverTimer = null;
  let liveTimer = null;
  let mutateTimer = null;
  let pendingVisibleRescan = false;
  let hijackStyle = document.getElementById("axon-hijack-style");
  if (!hijackStyle) {
    hijackStyle = document.createElement("style");
    hijackStyle.id = "axon-hijack-style";
    hijackStyle.textContent = '[data-gb-hijacked="1"]{display:none !important;}[data-gb-hijacked="clicking"]{position:fixed !important;left:-9999px !important;top:-9999px !important;opacity:0 !important;pointer-events:none !important;}[data-gb-chat-scroller="1"]::after{content:"";display:block;width:100%;height:var(--gb-chat-clearance,0px);flex:0 0 auto;pointer-events:none;}[data-gb-activating-mention="1"] .cdk-overlay-container,[data-gb-activating-mention="1"] .cdk-overlay-pane,[data-gb-activating-mention="1"] [role="menu"],[data-gb-activating-mention="1"] [role="listbox"]{opacity:0 !important;pointer-events:none !important;transition:none !important;animation:none !important;}.gb-path-reveal-btn{display:inline-flex;align-items:center;justify-content:center;vertical-align:middle;width:19px;height:19px;margin:0 2px 0 4px;padding:0;border-radius:5px;border:1px solid color-mix(in srgb,currentColor 18%,transparent);background:color-mix(in srgb,currentColor 7%,transparent);color:inherit;opacity:.68;cursor:pointer;line-height:1;transition:opacity .15s ease,background-color .15s ease,border-color .15s ease,color .15s ease,transform .12s ease;}.gb-path-reveal-btn:hover{opacity:1;color:#3367e8;border-color:rgba(51,103,232,.48);background:rgba(51,103,232,.14);}.gb-path-reveal-btn:active{transform:scale(.94);}.gb-path-reveal-btn[data-state="busy"]{opacity:.48;cursor:wait;}.gb-path-reveal-btn[data-state="ok"]{opacity:1;color:#1ea362;border-color:rgba(30,163,98,.48);background:rgba(30,163,98,.14);}.gb-path-reveal-btn[data-state="error"]{opacity:1;color:#d93829;border-color:rgba(217,56,41,.48);background:rgba(217,56,41,.14);}.gb-path-reveal-toast{position:fixed;z-index:2147483645;max-width:340px;padding:6px 10px;border-radius:8px;font-size:12px;line-height:1.4;font-family:system-ui,-apple-system,sans-serif;color:#fff;background:rgba(20,24,33,.92);border:1px solid rgba(255,255,255,.14);box-shadow:0 8px 24px rgba(0,0,0,.28);pointer-events:none;}.gb-path-reveal-toast[data-tone="error"]{background:rgba(166,34,26,.95);border-color:rgba(255,180,170,.3);}';
    (document.head || document.documentElement).append(hijackStyle);
  }
  const prevDestroy = globalThis.__AXON_ACTIVE_DESTROY__;
  if (typeof prevDestroy === "function") {
    try {
      prevDestroy();
    } catch {
    }
  }
  for (const staleHost of [...document.querySelectorAll("[data-axon-host]")]) {
    staleHost.remove();
  }
  for (const staleBtn of document.querySelectorAll("[data-gb-bridge-mode-btn]")) {
    staleBtn.remove();
  }
  const topHost = document.createElement("div");
  topHost.setAttribute("data-axon-host", "top");
  const bottomHost = document.createElement("div");
  bottomHost.setAttribute("data-axon-host", "bottom");
  const topShadow = topHost.attachShadow({ mode: effectiveShadowMode });
  const bottomShadow = bottomHost.attachShadow({ mode: effectiveShadowMode });
  const topStyle = document.createElement("style");
  topStyle.textContent = OVERLAY_CSS;
  const workflowStyle = document.createElement("style");
  workflowStyle.setAttribute("data-axon-workflow-style", "1");
  workflowStyle.textContent = `${WORKFLOW_CARD_CSS}
${PROJECT_DOCK_CSS}`;
  const bottomStyle = document.createElement("style");
  bottomStyle.textContent = OVERLAY_CSS;
  const topRoot = el7("div", { class: "gb-root", "data-theme": state.theme });
  const bottomRoot = el7("div", { class: "gb-root", "data-theme": state.theme });
  const particleLayer = el7("div", { class: "gb-particle-layer", "aria-hidden": "true" });
  topShadow.append(topStyle, workflowStyle, topRoot);
  bottomShadow.append(bottomStyle, bottomRoot);
  const isolateEditableKeys = (rootNode) => {
    if (!rootNode?.addEventListener) return;
    const stopIfEditable = (ev) => {
      const path = typeof ev.composedPath === "function" ? ev.composedPath() : [ev.target];
      if (path.some(isEditableElement)) {
        ev.stopPropagation?.();
      }
    };
    rootNode.addEventListener("keydown", stopIfEditable);
    rootNode.addEventListener("keypress", stopIfEditable);
    rootNode.addEventListener("keyup", stopIfEditable);
  };
  isolateEditableKeys(topRoot);
  isolateEditableKeys(bottomRoot);
  const ctx = (
    /** @type {OverlayContext} */
    {
      bus,
      state,
      transport,
      topHost,
      bottomHost,
      topShadow,
      topRoot,
      bottomRoot,
      particleLayer,
      isDestroyed: () => destroyed,
      isTrustedClick,
      fillChatTicketDraft,
      getIslandHovered: () => islandHovered,
      clearIslandHoverTimer: () => {
        if (islandHoverTimer) clearTimeout(islandHoverTimer);
        islandHoverTimer = null;
      },
      /** @param {string} text @param {string} [tone] */
      showToast(text, tone = "info") {
        state.toast = { text, tone };
        renderTop();
        if (toastTimer) clearTimeout(toastTimer);
        toastTimer = setTimeout(() => {
          state.toast = null;
          renderTop();
        }, 3e3);
      },
      /** @param {string} nextTheme */
      setTheme(nextTheme) {
        state.theme = nextTheme;
        topRoot.setAttribute("data-theme", nextTheme);
        bottomRoot.setAttribute("data-theme", nextTheme);
        try {
          projectDock?.setTheme(nextTheme);
        } catch {
        }
      },
      renderTop: () => renderTop(),
      renderBottom: (skipSync = false) => island.renderBottom(skipSync),
      renderAll: () => renderAll()
    }
  );
  const sessionSync = createSessionSyncBridge(ctx);
  Object.assign(ctx, {
    defaultConnectorName: sessionSync.defaultConnectorName,
    effectiveConnectorName: sessionSync.effectiveConnectorName,
    setConnectorName: sessionSync.setConnectorName,
    setSkipWebConsent: sessionSync.setSkipWebConsent,
    localExtensionVersion: sessionSync.localExtensionVersion,
    loadDismissedUpdateVersion: sessionSync.loadDismissedUpdateVersion,
    saveDismissedUpdateVersion: sessionSync.saveDismissedUpdateVersion,
    hasPendingUpdateBanner: sessionSync.hasPendingUpdateBanner,
    checkForRepoUpdate: sessionSync.checkForRepoUpdate,
    bindSentHomeTicket: sessionSync.bindSentHomeTicket,
    fillCurrentChatTicket: sessionSync.fillCurrentChatTicket,
    markChatPathActivated: sessionSync.markChatPathActivated,
    unmarkChatPathActivated: sessionSync.unmarkChatPathActivated,
    currentChatSession: sessionSync.currentChatSession,
    isConnectorActiveNow: sessionSync.isConnectorActiveNow,
    commitPendingDraftActivation: sessionSync.commitPendingDraftActivation,
    syncConnectorActiveState: sessionSync.syncConnectorActiveState,
    triggerDeactivateConnector: sessionSync.triggerDeactivateConnector,
    triggerActivateConnector: sessionSync.triggerActivateConnector,
    submitSessionMode: sessionSync.submitSessionMode,
    ensureRunningPoll: sessionSync.ensureRunningPoll,
    refreshAll: sessionSync.refreshAll,
    clearPendingHomeTicket: sessionSync.clearPendingHomeTicket,
    resetHomeDraftKey: sessionSync.resetHomeDraftKey
  });
  const policy = createPolicyController(ctx);
  Object.assign(ctx, policy);
  const domProbe = createDomProbeController(ctx);
  Object.assign(ctx, domProbe);
  const interject = createInterjectQueue(ctx);
  Object.assign(ctx, {
    triggerActivateMorph: interject.triggerActivateMorph,
    triggerDotAbsorbFlash: interject.triggerDotAbsorbFlash,
    launchNoteParticlesToDot: interject.launchNoteParticlesToDot,
    syncNoteCountDisplay: interject.syncNoteCountDisplay,
    submitEnqueueNote: interject.submitEnqueueNote,
    submitCancelNote: interject.submitCancelNote,
    renderNotesDrawerBody: interject.renderNotesDrawerBody,
    isTypingInNoteInput: interject.isTypingInNoteInput
  });
  const approval = createApprovalCardController(ctx);
  Object.assign(ctx, approval);
  const drawer = createDrawerViewsController(ctx);
  Object.assign(ctx, drawer);
  const island = createIslandBarController(ctx);
  Object.assign(ctx, {
    applyIslandCompactInPlace: island.applyIslandCompactInPlace,
    setIslandExpanded: island.setIslandExpanded,
    syncAnchors: island.syncAnchors,
    scheduleTrack: island.scheduleTrack,
    cancelShuttle: island.cancelShuttle,
    snapshotBottomRect: island.snapshotBottomRect,
    persistDockState: island.persistDockState,
    restorePaddedContainer: island.restorePaddedContainer,
    restoreChatClearance: island.restoreChatClearance,
    syncChatBottomClearance: island.syncChatBottomClearance,
    getActiveMcpSignal: island.getActiveMcpSignal,
    triggerRecentMcpGlow: island.triggerRecentMcpGlow,
    getLegacyRunningApproval: island.getLegacyRunningApproval,
    isCurrentSessionItem: island.isCurrentSessionItem,
    getCachedPill: island.getCachedPill,
    isShuttleActive: island.isShuttleActive,
    getLastIsHomeMode: island.getLastIsHomeMode,
    getLastPathname: island.getLastPathname,
    openOrToggleDrawer: island.openOrToggleDrawer,
    closeDrawerWithSmoothIsland: island.closeDrawerWithSmoothIsland
  });
  let workflowCards = null;
  try {
    workflowCards = createWorkflowCards(ctx);
  } catch {
    workflowCards = null;
  }
  let projectDock = null;
  try {
    projectDock = createProjectDock(ctx);
  } catch {
    projectDock = null;
  }
  function renderTop() {
    const rootNode = (
      /** @type {ShadowRoot | Document | null} */
      topRoot.getRootNode?.()
    );
    const activeEl = (
      /** @type {(HTMLElement & { selectionStart?: number | null, selectionEnd?: number | null }) | null} */
      rootNode?.activeElement ?? null
    );
    const keepNoteFocus = activeEl?.getAttribute?.("data-gb-note-input") === "1";
    const activeDataField = !keepNoteFocus ? activeEl?.getAttribute?.("data-field") : "";
    const keepFieldSelector = keepNoteFocus ? '[data-gb-note-input="1"]' : activeDataField && /^[a-zA-Z0-9_-]+$/.test(activeDataField) ? `[data-field="${activeDataField}"]` : "";
    const selStart = keepFieldSelector ? activeEl.selectionStart : null;
    const selEnd = keepFieldSelector ? activeEl.selectionEnd : null;
    const stack = el7("div", { class: "gb-stack" });
    if (state.toast) {
      stack.append(el7("div", { class: "gb-toast", "data-tone": state.toast.tone, text: state.toast.text }));
    }
    const pickerNode = approval.renderConnectorPickerCard();
    if (pickerNode) stack.append(pickerNode);
    const drawerNode = drawer.renderDrawer();
    if (drawerNode) stack.append(drawerNode);
    const approvalNode = approval.renderApprovalCard();
    if (approvalNode) {
      stack.append(approvalNode);
    } else {
      const webNode = approval.renderWebConsentCard();
      if (webNode) stack.append(webNode);
    }
    if (workflowCards) {
      try {
        const wfNodes = workflowCards.renderCards();
        if (Array.isArray(wfNodes) && wfNodes.length > 0) {
          stack.append(...wfNodes);
        }
      } catch {
      }
    }
    if (keepNoteFocus && state.drawerTab === "notes" && !state.noteSubmitting && !state.toast && !pickerNode && !approvalNode && !stack.querySelector(".gb-web-card")) {
      const curWrap = topRoot.querySelector(".gb-notes-wrap");
      const nextWrap = stack.querySelector(".gb-notes-wrap");
      if (curWrap && nextWrap) {
        const curList = curWrap.querySelector(".gb-notes-list, .gb-empty");
        const nextList = nextWrap.querySelector(".gb-notes-list, .gb-empty");
        if (curList && nextList) {
          curList.replaceWith(nextList);
        } else if (!curList && nextList) {
          curWrap.append(nextList);
        }
        island.syncChatBottomClearance();
        return;
      }
    }
    topRoot.replaceChildren(stack);
    if (keepFieldSelector) {
      const nextInput = (
        /** @type {(HTMLInputElement | HTMLTextAreaElement) | null} */
        topRoot.querySelector(keepFieldSelector)
      );
      if (nextInput && !nextInput.disabled) {
        nextInput.focus?.();
        if (selStart !== null && selEnd !== null && typeof nextInput.setSelectionRange === "function") {
          try {
            nextInput.setSelectionRange(selStart, selEnd);
          } catch {
          }
        }
      }
    }
    island.syncChatBottomClearance();
  }
  function renderAll() {
    island.syncAnchors();
    renderTop();
    island.renderBottom();
    try {
      projectDock?.syncFromDashboard();
    } catch {
    }
  }
  const unsubLangChange = onLangChange(() => {
    if (!destroyed) renderAll();
  });
  if (transport.mode === "extension") {
    loadCachedLangPref().then(() => {
      if (!destroyed) renderAll();
    });
  }
  let unsubSkipStorage = null;
  if (typeof transport.getSkipWebConsent === "function") {
    Promise.resolve(transport.getSkipWebConsent()).then((enabled) => {
      if (destroyed) return;
      const nextVal = Boolean(enabled);
      if (nextVal !== state.skipWebConsent) {
        state.skipWebConsent = nextVal;
        if (nextVal) state.handledFingerprints.clear();
        renderTop();
        domProbe.scanWebConsent();
      }
    }).catch(() => {
    });
  } else if (transport.mode !== "extension") {
    try {
      state.skipWebConsent = localStorage.getItem("axon_web_bridge_skip_web_consent_v2") === "1";
    } catch {
    }
  }
  if (typeof transport.onSkipWebConsentChange === "function") {
    unsubSkipStorage = transport.onSkipWebConsentChange((nextVal) => {
      if (destroyed) return;
      const enabled = Boolean(nextVal);
      if (enabled === state.skipWebConsent) return;
      state.skipWebConsent = enabled;
      if (enabled) state.handledFingerprints.clear();
      renderTop();
      island.renderBottom();
      domProbe.scanWebConsent();
    });
  }
  let unsubConnectorStorage = null;
  if (typeof transport.getConnectorName === "function") {
    Promise.resolve(transport.getConnectorName()).then((saved) => {
      if (destroyed) return;
      const raw = normalizeConnectorName(saved);
      const cleaned = isNonConnectorMenuText(raw) ? "" : raw;
      if (raw && !cleaned && typeof transport.setConnectorName === "function") {
        Promise.resolve(transport.setConnectorName("")).catch(() => {
        });
      }
      if (cleaned !== state.connectorName) {
        state.connectorName = cleaned;
        state.connectorNameDraft = cleaned || sessionSync.defaultConnectorName;
        domProbe.scanWebConsent();
        renderTop();
        island.renderBottom();
      }
    }).catch(() => {
    });
  } else if (transport.mode !== "extension") {
    try {
      const saved = normalizeConnectorName(localStorage.getItem("axon_web_bridge_connector_name") || "");
      state.connectorName = saved;
      state.connectorNameDraft = saved || sessionSync.defaultConnectorName;
    } catch {
    }
  }
  if (typeof transport.onConnectorNameChange === "function") {
    unsubConnectorStorage = transport.onConnectorNameChange((nextVal) => {
      if (destroyed) return;
      const cleaned = normalizeConnectorName(nextVal);
      if (cleaned === state.connectorName) return;
      state.connectorName = cleaned;
      state.connectorNameDraft = cleaned || sessionSync.defaultConnectorName;
      domProbe.scanWebConsent();
      renderTop();
      island.renderBottom();
    });
  }
  const onIslandMouseEnter = () => {
    islandHovered = true;
    if (destroyed || !island.getLastIsHomeMode() || island.isExplicitComposer() || island.isShuttleActive()) return;
    if (islandHoverTimer) clearTimeout(islandHoverTimer);
    islandHoverTimer = setTimeout(() => {
      if (destroyed || !island.getLastIsHomeMode() || state.islandExpanded) return;
      island.setIslandExpanded(true);
    }, 80);
  };
  const onIslandMouseLeave = () => {
    islandHovered = false;
    if (islandHoverTimer) clearTimeout(islandHoverTimer);
    if (destroyed || !state.islandExpanded) return;
    islandHoverTimer = setTimeout(() => {
      if (destroyed || islandHovered || !state.islandExpanded) return;
      island.setIslandExpanded(false);
    }, 340);
  };
  bottomRoot.addEventListener("mouseenter", onIslandMouseEnter);
  bottomRoot.addEventListener("mouseleave", onIslandMouseLeave);
  sessionSync.loadDismissedUpdateVersion().then((ver) => {
    if (destroyed || !ver) return;
    state.dismissedUpdateVersion = ver;
    island.renderBottom();
    if (state.drawerTab === "settings") renderTop();
  });
  const onKeyDown = (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      const path2 = event.composedPath?.() ?? [event.target];
      const inOverlay = path2.some((n) => n === topHost || n === bottomHost);
      if (!inOverlay) {
        sessionSync.commitPendingDraftActivation();
      }
      island.scheduleTrack(620, true);
    }
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const path = event.composedPath?.() ?? [event.target];
    if (path.some(isEditableElement)) return;
    if (event.key === "Escape") {
      if (state.allowMenuItemId) {
        state.allowMenuItemId = null;
        renderTop();
      } else if (state.projectMenuOpen) {
        state.projectMenuOpen = false;
        renderTop();
      } else if (state.workspaceAddForm) {
        if (!state.workspaceAddForm.submitting) {
          state.workspaceAddForm = null;
          renderAll();
        }
      } else if (state.riskConfirm) {
        state.riskConfirm = null;
        renderTop();
      } else if (state.connectorPicker) {
        state.connectorPicker = null;
        renderAll();
      } else if (state.drawerTab) {
        island.closeDrawerWithSmoothIsland();
      } else if (state.islandExpanded) {
        if (islandHoverTimer) clearTimeout(islandHoverTimer);
        island.setIslandExpanded(false);
      }
    }
  };
  document.addEventListener("keydown", onKeyDown);
  const onResize = () => island.scheduleTrack(200, true);
  const onPopState = () => island.scheduleTrack(640, true);
  const onPageShow = () => island.scheduleTrack(640, true);
  const onPageHide = () => {
    const rect = island.getShuttlePersistRect();
    island.persistDockState(rect, island.getLastIsHomeMode(), true);
  };
  const onTransitionEnd = () => island.syncAnchors(false);
  const onPageClick = (event) => {
    const target = (
      /** @type {Node | null} */
      event.target
    );
    if (target === topHost || target === bottomHost || topHost.contains(target) || bottomHost.contains(target)) {
      return;
    }
    const clickedBtn = target instanceof Element ? target.closest?.("button") : null;
    if (clickedBtn && state.connectorDraftActive) {
      const btnHint = `${clickedBtn.getAttribute?.("aria-label") || ""} ${clickedBtn.textContent || ""}`.toLowerCase();
      if (btnHint.includes("send") || btnHint.includes("发送") || clickedBtn.className?.includes?.("send")) {
        sessionSync.commitPendingDraftActivation();
      }
    }
    onPageHide();
    if (state.allowMenuItemId || state.projectMenuOpen) {
      state.allowMenuItemId = null;
      state.projectMenuOpen = false;
      renderTop();
    }
    if (state.islandExpanded && !state.drawerTab) {
      if (islandHoverTimer) clearTimeout(islandHoverTimer);
      island.setIslandExpanded(false);
    }
    island.scheduleTrack(620, true);
  };
  window.addEventListener("resize", onResize, { passive: true });
  window.addEventListener("popstate", onPopState);
  window.addEventListener("pageshow", onPageShow);
  window.addEventListener("pagehide", onPageHide);
  window.addEventListener("beforeunload", onPageHide);
  document.addEventListener("transitionend", onTransitionEnd, true);
  document.addEventListener("click", onPageClick, true);
  const onVisibilityChange = () => {
    if (destroyed) return;
    if (document.hidden) {
      island.cancelTrackRaf();
      if (mutateTimer) clearTimeout(mutateTimer);
      return;
    }
    const hadPending = pendingVisibleRescan;
    pendingVisibleRescan = false;
    island.syncAnchors(true);
    if (hadPending || (location.pathname || "/") !== island.getLastPathname()) {
      island.scheduleTrack(320, false);
    }
    domProbe.scanWebConsent();
    domProbe.scanRevealablePaths();
    domProbe.scanDomMcpActivity();
    sessionSync.syncConnectorActiveState(true);
    if (transport.mode === "extension" && !state.loading) {
      sessionSync.refreshAll(false, true);
    }
  };
  document.addEventListener("visibilitychange", onVisibilityChange);
  const observer = new MutationObserver((records) => {
    if (document.hidden) {
      pendingVisibleRescan = true;
      return;
    }
    let external = false;
    let instantConsent = false;
    let checkedAdded = 0;
    for (const rec of records) {
      const t = rec.target;
      if (!t) continue;
      if (t === topHost || t === bottomHost || topHost.contains(t) || bottomHost.contains(t)) continue;
      if (t instanceof Element && (t.hasAttribute("data-gb-bridge-mode-btn") || t.hasAttribute("data-gb-path-reveal") || t.hasAttribute("data-gb-path-toast"))) {
        continue;
      }
      const addedNodes = rec.addedNodes;
      if (addedNodes && addedNodes.length > 0) {
        let allBridgeNodes = true;
        for (let i = 0; i < addedNodes.length; i++) {
          const n = addedNodes[i];
          if (!(n instanceof Element) || !n.hasAttribute("data-gb-path-reveal") && !n.hasAttribute("data-gb-path-toast")) {
            allBridgeNodes = false;
            break;
          }
        }
        if (allBridgeNodes) continue;
      }
      external = true;
      if (!instantConsent && addedNodes && addedNodes.length > 0 && checkedAdded < MAX_INSTANT_CONSENT_CHECKS) {
        for (let i = 0; i < addedNodes.length && checkedAdded < MAX_INSTANT_CONSENT_CHECKS; i++) {
          const added = addedNodes[i];
          if (!(added instanceof Element)) continue;
          checkedAdded += 1;
          const tag = added.tagName;
          if (tag === "REMY-CONFIRMATION-CARD-V2" || tag === "REMY-CONFIRMATION-CARD" || added.hasAttribute?.("data-preview-consent-card") || added.matches?.(CONSENT_CARD_SELECTOR)) {
            instantConsent = true;
            break;
          }
          if (added.childElementCount > 0 && added.childElementCount <= 12) {
            if (added.querySelector?.(CONSENT_CARD_SELECTOR)) {
              instantConsent = true;
              break;
            }
          }
        }
      }
    }
    if (!external) return;
    if ((location.pathname || "/") !== island.getLastPathname()) {
      island.scheduleTrack(560, true);
      try {
        projectDock?.onRouteChange(location.pathname || "/");
      } catch {
      }
    }
    if (instantConsent) {
      domProbe.scanWebConsent();
    }
    if (mutateTimer) clearTimeout(mutateTimer);
    mutateTimer = setTimeout(() => {
      if (destroyed || document.hidden) {
        if (document.hidden) pendingVisibleRescan = true;
        return;
      }
      island.syncAnchors(true);
      domProbe.scanWebConsent();
      domProbe.scanRevealablePaths();
      domProbe.scanDomMcpActivity();
      sessionSync.syncConnectorActiveState(true);
    }, 260);
  });
  observer.observe(document.body, { childList: true, subtree: true });
  countdownTimer = setInterval(() => {
    if (destroyed || document.hidden) return;
    for (const node of topShadow.querySelectorAll("[data-countdown-for]")) {
      const exp = node.getAttribute("data-expires-at");
      if (exp) node.textContent = formatRemaining2(exp);
    }
  }, 1e3);
  if (transport.mode === "extension") {
    const scheduleLivePoll = () => {
      if (destroyed) return;
      const busy = !document.hidden && (domProbe.scanDomMcpActivity() || state.dashboard?.activeCalls?.some((call) => call && island.isCurrentSessionItem(call)) || island.getLegacyRunningApproval());
      const delay = document.hidden ? 6e3 : busy ? 850 : 3e3;
      liveTimer = setTimeout(async () => {
        if (destroyed) return;
        if (!document.hidden && !state.loading && state.decidingIds.size === 0 && state.policySaveState !== "saving") {
          await sessionSync.refreshAll(false, true);
          workflowCards?.pollWorkflowState();
        }
        scheduleLivePoll();
      }, delay);
    };
    scheduleLivePoll();
  }
  island.renderBottom();
  island.syncAnchors();
  island.scheduleTrack(600);
  sessionSync.refreshAll(true, false);
  workflowCards?.pollWorkflowState();
  domProbe.scanWebConsent();
  if (typeof transport.checkUpdate === "function" || transport.mode === "extension") {
    const initialDelay = typeof transport.checkUpdate === "function" && transport.mode !== "extension" ? 0 : 2400;
    updateCheckTimer = setTimeout(() => {
      if (!destroyed) sessionSync.checkForRepoUpdate({ force: false, quiet: true });
    }, initialDelay);
  }
  function destroyOverlay() {
    if (destroyed) return;
    destroyed = true;
    if (globalThis.__AXON_ACTIVE_DESTROY__ === destroyOverlay) {
      globalThis.__AXON_ACTIVE_DESTROY__ = null;
    }
    unsubLangChange?.();
    unsubSkipStorage?.();
    unsubConnectorStorage?.();
    bottomRoot.removeEventListener("mouseenter", onIslandMouseEnter);
    bottomRoot.removeEventListener("mouseleave", onIslandMouseLeave);
    document.removeEventListener("keydown", onKeyDown);
    window.removeEventListener("resize", onResize);
    window.removeEventListener("popstate", onPopState);
    window.removeEventListener("pageshow", onPageShow);
    window.removeEventListener("pagehide", onPageHide);
    window.removeEventListener("beforeunload", onPageHide);
    document.removeEventListener("transitionend", onTransitionEnd, true);
    document.removeEventListener("click", onPageClick, true);
    document.removeEventListener("visibilitychange", onVisibilityChange);
    observer.disconnect();
    island.cleanupTimers();
    sessionSync.cleanupTimers();
    interject.cleanupTimers();
    try {
      workflowCards?.destroy();
    } catch {
    }
    try {
      projectDock?.destroy();
    } catch {
    }
    island.restorePaddedContainer();
    island.restoreChatClearance();
    for (const elNode of document.querySelectorAll("[data-gb-hijacked]")) {
      elNode.removeAttribute("data-gb-hijacked");
    }
    domProbe.clearRevealablePathButtons();
    document.documentElement?.removeAttribute?.("data-gb-activating-mention");
    hijackStyle?.remove();
    if (toastTimer) clearTimeout(toastTimer);
    if (mutateTimer) clearTimeout(mutateTimer);
    if (liveTimer) clearTimeout(liveTimer);
    if (updateCheckTimer) clearTimeout(updateCheckTimer);
    if (islandHoverTimer) clearTimeout(islandHoverTimer);
    if (countdownTimer) clearInterval(countdownTimer);
    topHost.remove();
    bottomHost.remove();
    bus.emit("overlay:destroy");
  }
  globalThis.__AXON_ACTIVE_DESTROY__ = destroyOverlay;
  return {
    refresh: async (reset = false) => {
      await sessionSync.refreshAll(reset, false);
      await workflowCards?.pollWorkflowState();
    },
    setTheme: ctx.setTheme,
    /** @param {string} tab */
    openDrawer: (tab) => {
      state.drawerTab = tab;
      state.moreSettingsOpen = false;
      state.riskConfirm = null;
      renderAll();
    },
    rescanConsent: () => domProbe.scanWebConsent(),
    rescanPaths: () => domProbe.scanRevealablePaths(),
    activateConnector: (overrideName = "") => sessionSync.triggerActivateConnector(overrideName),
    deactivateConnector: () => sessionSync.triggerDeactivateConnector(),
    destroy: destroyOverlay
  };
}
export {
  BUILTIN_GEMINI_APPS,
  activateGeminiConnector,
  compareReleaseVersions,
  deactivateGeminiConnector,
  extractConnectorMenuCandidates,
  extractRevealableLocalPath,
  fillChatTicketDraft,
  findComposerEditor,
  hasConnectorMentionInEditor,
  isBridgeConsentCard,
  isCodeInModelReply,
  mountAxonOverlay,
  parseMentionMenuItem,
  pickAutoWebConsentButton
};

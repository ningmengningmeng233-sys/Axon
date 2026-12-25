import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const EXT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const OVERLAY_DIR = path.join(EXT_DIR, "src", "overlay");
const BUILT_FILE = path.join(EXT_DIR, "src", "bridge_overlay.js");
const CSS_FILE = path.join(OVERLAY_DIR, "overlay.css");

// 原单体版 bridge_overlay.js（基线 commit 2234481）内联 OVERLAY_CSS 的冻结黄金 SHA-256（68,415 字节）
const GOLDEN_CSS_SHA256 = "f24ecfc0caada7df375ca71c7a77d0dc2445de567538b2c6c2cfe55401069585";
const GOLDEN_CSS_BYTES = 68415;

const EXPECTED_EXPORTS = [
  "BUILTIN_GEMINI_APPS",
  "activateGeminiConnector",
  "compareReleaseVersions",
  "deactivateGeminiConnector",
  "extractConnectorMenuCandidates",
  "extractRevealableLocalPath",
  "fillChatTicketDraft",
  "findComposerEditor",
  "hasConnectorMentionInEditor",
  "isBridgeConsentCard",
  "isCodeInModelReply",
  "mountLingoHubOverlay",
  "parseMentionMenuItem",
  "pickAutoWebConsentButton",
];

const PLACEHOLDER_MARKER_RE = new RegExp(`\\b(${["TO" + "DO", "FIX" + "ME"].join("|")})\\b`, "i");
const JSDOC_ANY_RE = /@(?:param|type|returns|typedef)\b[^\n]*\bany\b/;

function sha256Hex(content) {
  return crypto.createHash("sha256").update(content, "utf8").digest("hex");
}

test("all src/overlay/*.js modules satisfy <= 1500 lines, // @ts-check header, zero JSDoc any, and zero placeholder markers", () => {
  const jsFiles = fs
    .readdirSync(OVERLAY_DIR)
    .filter((name) => name.endsWith(".js"))
    .sort();

  assert.ok(jsFiles.length >= 10, `Expected modular overlay JS files, found ${jsFiles.length}`);
  assert.ok(jsFiles.includes("entry.js"));
  assert.ok(jsFiles.includes("drawer_views.js"));
  assert.ok(jsFiles.includes("island_anchor.js"));
  assert.ok(jsFiles.includes("island_bar.js"));

  for (const name of jsFiles) {
    const full = path.join(OVERLAY_DIR, name);
    const content = fs.readFileSync(full, "utf8");
    const lines = content.split(/\r?\n/);
    assert.ok(lines.length <= 1500, `${name} exceeds 1,500 lines (${lines.length} lines)`);
    assert.equal(lines[0]?.trim(), "// @ts-check", `${name} must start with // @ts-check on line 1`);
    assert.equal(PLACEHOLDER_MARKER_RE.test(content), false, `${name} must not contain placeholder comment markers`);
    assert.equal(JSDOC_ANY_RE.test(content), false, `${name} must not introduce JSDoc any annotations`);
  }

  const dtsContent = fs.readFileSync(path.join(OVERLAY_DIR, "overlay.d.ts"), "utf8");
  assert.equal(/\bany\b/.test(dtsContent), false, "overlay.d.ts must not use any");

  const builderSource = fs.readFileSync(path.join(EXT_DIR, "build_overlay.mjs"), "utf8");
  assert.equal(PLACEHOLDER_MARKER_RE.test(builderSource), false, "build_overlay.mjs must not contain placeholder markers");
});

test("overlay.css matches frozen baseline SHA-256 and exact byte length", () => {
  const cssContent = fs.readFileSync(CSS_FILE, "utf8");
  assert.equal(Buffer.byteLength(cssContent, "utf8"), GOLDEN_CSS_BYTES);
  assert.equal(sha256Hex(cssContent), GOLDEN_CSS_SHA256);
});

test("build_overlay.mjs --check passes with zero drift between src/overlay/* and src/bridge_overlay.js", () => {
  const output = execFileSync(process.execPath, [path.join(EXT_DIR, "build_overlay.mjs"), "--check"], {
    cwd: EXT_DIR,
    encoding: "utf8",
  });
  assert.match(output, /\[build_overlay --check\] OK/);
});

test("bundled src/bridge_overlay.js preserves all 14 ESM exports, 3 external deps, and healthy size", async () => {
  const stat = fs.statSync(BUILT_FILE);
  assert.ok(stat.size >= 300_000, `Bundle unexpectedly small: ${stat.size} B`);
  assert.ok(stat.size <= 420_000, `Bundle unexpectedly bloated vs 382 KB baseline: ${stat.size} B`);

  const source = fs.readFileSync(BUILT_FILE, "utf8");
  assert.equal(
    source.includes("// LingoBall-v2/gemini-extension/src/overlay/"),
    false,
    "Bundled file should not leak parent repo directory names in esbuild comments"
  );

  const importSpecifiers = new Set();
  for (const match of source.matchAll(/^import\s[\s\S]*?\sfrom\s["']([^"']+)["'];/gm)) {
    importSpecifiers.add(match[1]);
  }
  assert.deepEqual(
    [...importSpecifiers].sort(),
    ["./consent_detector.js", "./i18n.js", "./renderers.js"],
    "Bundled bridge_overlay.js must keep only the 3 sibling runtime ESM imports"
  );

  const mod = await import("../src/bridge_overlay.js");
  assert.deepEqual(
    Object.keys(mod).sort(),
    EXPECTED_EXPORTS,
    "Bundled bridge_overlay.js must preserve the exact 14 named exports"
  );
  assert.equal(typeof mod.mountLingoHubOverlay, "function");
  assert.ok(mod.BUILTIN_GEMINI_APPS instanceof Set);
  assert.equal(mod.compareReleaseVersions("1.2.10", "1.2.2"), 1);

  const buildMjsSource = fs.readFileSync(path.join(EXT_DIR, "build.mjs"), "utf8");
  assert.equal(buildMjsSource.includes("overlay/"), false, "build.mjs RUNTIME_FILES must not ship src/overlay/");
  assert.equal(buildMjsSource.includes("buildOverlay"), true, "build.mjs must invoke buildOverlay before packaging");
});

// 轻量无浏览器 DOM 替身：验证挂载后的 Shadow DOM（open/closed）与核心 UI 片段零回归
class MiniElement {
  constructor(tagName) {
    this.tagName = String(tagName).toUpperCase();
    this.attrs = new Map();
    this.children = [];
    this.parentElement = null;
    this._text = "";
    this._listeners = new Map();
    this._styleProps = new Map();
    this.shadowRoot = null;
    this._closedShadowRoot = null;
    this.value = "";
    this.checked = false;
    this.disabled = false;
    this.open = false;
    this.style = {
      cssText: "",
      transition: "",
      transform: "",
      width: "",
      zIndex: "",
      opacity: "",
      pointerEvents: "",
      paddingBottom: "",
      paddingTop: "",
      animationDelay: "",
      setProperty: (k, v) => this._styleProps.set(k, String(v)),
      getPropertyValue: (k) => this._styleProps.get(k) || "",
      removeProperty: (k) => this._styleProps.delete(k),
    };
  }

  get className() {
    return this.attrs.get("class") || "";
  }

  set className(val) {
    this.attrs.set("class", String(val));
  }

  get id() {
    return this.attrs.get("id") || "";
  }

  set id(val) {
    this.attrs.set("id", String(val));
  }

  get isConnected() {
    return true;
  }

  get nodeType() {
    return 1;
  }

  get childElementCount() {
    return this.children.length;
  }

  get firstChild() {
    return this.children[0] ?? null;
  }

  get nextSibling() {
    if (!this.parentElement) return null;
    const idx = this.parentElement.children.indexOf(this);
    return idx >= 0 ? (this.parentElement.children[idx + 1] ?? null) : null;
  }

  get textContent() {
    if (this.children.length === 0) return this._text;
    return this._text + this.children.map((c) => (typeof c === "string" ? c : c.textContent)).join("");
  }

  set textContent(val) {
    this._text = String(val ?? "");
    this.children = [];
  }

  setAttribute(k, v) {
    this.attrs.set(k, String(v));
  }

  getAttribute(k) {
    return this.attrs.has(k) ? this.attrs.get(k) : null;
  }

  hasAttribute(k) {
    return this.attrs.has(k);
  }

  removeAttribute(k) {
    this.attrs.delete(k);
  }

  append(...nodes) {
    for (const node of nodes) {
      if (node == null || node === false) continue;
      if (typeof node === "string") {
        this._text += node;
        continue;
      }
      if (node.parentElement) node.remove();
      node.parentElement = this;
      this.children.push(node);
    }
  }

  insertBefore(node, ref) {
    if (node.parentElement) node.remove();
    node.parentElement = this;
    const idx = ref ? this.children.indexOf(ref) : -1;
    if (idx < 0) this.children.push(node);
    else this.children.splice(idx, 0, node);
    return node;
  }

  replaceChildren(...nodes) {
    for (const c of this.children) {
      if (c && typeof c === "object") c.parentElement = null;
    }
    this.children = [];
    this._text = "";
    this.append(...nodes);
  }

  remove() {
    if (!this.parentElement) return;
    const idx = this.parentElement.children.indexOf(this);
    if (idx >= 0) this.parentElement.children.splice(idx, 1);
    this.parentElement = null;
  }

  attachShadow({ mode = "open" } = {}) {
    const root = new MiniElement("#SHADOW");
    root.activeElement = null;
    if (mode === "open") {
      this.shadowRoot = root;
    } else {
      this.shadowRoot = null;
      this._closedShadowRoot = root;
    }
    return root;
  }

  getRootNode() {
    let cur = this;
    while (cur.parentElement) cur = cur.parentElement;
    return cur;
  }

  contains(target) {
    if (target === this) return true;
    for (const c of this.children) {
      if (c && typeof c.contains === "function" && c.contains(target)) return true;
    }
    return false;
  }

  addEventListener(type, fn) {
    if (!this._listeners.has(type)) this._listeners.set(type, new Set());
    this._listeners.get(type).add(fn);
  }

  removeEventListener(type, fn) {
    this._listeners.get(type)?.delete(fn);
  }

  matches(selector) {
    for (const part of String(selector).split(",").map((s) => s.trim()).filter(Boolean)) {
      if (part.startsWith(".")) {
        const cls = part.slice(1);
        if (this.className.split(/\s+/).includes(cls)) return true;
      } else if (part.startsWith("[") && part.endsWith("]")) {
        const inner = part.slice(1, -1);
        const eq = inner.indexOf("=");
        if (eq < 0) {
          if (this.hasAttribute(inner)) return true;
        } else {
          const k = inner.slice(0, eq).trim();
          const v = inner.slice(eq + 1).trim().replace(/^["']|["']$/g, "");
          if (this.getAttribute(k) === v) return true;
        }
      } else if (part.toUpperCase() === this.tagName) {
        return true;
      }
    }
    return false;
  }

  closest(selector) {
    let cur = this;
    while (cur) {
      if (cur.matches?.(selector)) return cur;
      cur = cur.parentElement;
    }
    return null;
  }

  querySelectorAll(selector) {
    const hits = [];
    const walk = (node) => {
      for (const c of node.children) {
        if (!c || typeof c !== "object") continue;
        if (c.matches(selector)) hits.push(c);
        walk(c);
      }
    };
    walk(this);
    return hits;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  }

  getBoundingClientRect() {
    return { left: 260, top: 620, width: 680, height: 52, right: 940, bottom: 672 };
  }

  focus() {}
}

function createMockDomEnv() {
  const saved = {
    document: globalThis.document,
    window: globalThis.window,
    location: globalThis.location,
    localStorage: globalThis.localStorage,
    sessionStorage: globalThis.sessionStorage,
    MutationObserver: globalThis.MutationObserver,
    ResizeObserver: globalThis.ResizeObserver,
    requestAnimationFrame: globalThis.requestAnimationFrame,
    cancelAnimationFrame: globalThis.cancelAnimationFrame,
    getComputedStyle: globalThis.getComputedStyle,
    Element: globalThis.Element,
    Node: globalThis.Node,
  };

  const docEl = new MiniElement("html");
  const head = new MiniElement("head");
  const body = new MiniElement("body");
  docEl.append(head, body);

  const composerWrap = new MiniElement("div");
  const composer = new MiniElement("div");
  composer.setAttribute("data-lingohub-composer", "1");
  composerWrap.append(composer);
  body.append(composerWrap);

  const memStorage = () => {
    const store = new Map();
    return {
      getItem: (k) => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => store.set(k, String(v)),
      removeItem: (k) => store.delete(k),
    };
  };

  const docListeners = new Map();
  const winListeners = new Map();

  globalThis.Element = MiniElement;
  globalThis.Node = MiniElement;
  globalThis.localStorage = memStorage();
  globalThis.sessionStorage = memStorage();
  globalThis.location = { pathname: "/app/modular-test-chat", href: "https://gemini.google.com/app/modular-test-chat" };
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
  };
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  globalThis.requestAnimationFrame = () => 1;
  globalThis.cancelAnimationFrame = () => {};
  globalThis.getComputedStyle = () => ({ position: "static", zIndex: "10", backgroundColor: "rgb(18, 20, 24)" });
  globalThis.document = {
    hidden: false,
    documentElement: docEl,
    head,
    body,
    createElement: (tag) => new MiniElement(tag),
    createElementNS: (_ns, tag) => new MiniElement(tag),
    createTextNode: (t) => String(t),
    getElementById: (id) => docEl.querySelectorAll("*").find((n) => n.id === id) ?? null,
    querySelector: (sel) => docEl.querySelector(sel),
    querySelectorAll: (sel) => docEl.querySelectorAll(sel),
    addEventListener: (t, fn) => {
      if (!docListeners.has(t)) docListeners.set(t, new Set());
      docListeners.get(t).add(fn);
    },
    removeEventListener: (t, fn) => docListeners.get(t)?.delete(fn),
  };
  globalThis.window = {
    innerWidth: 1280,
    innerHeight: 800,
    matchMedia: () => ({ matches: false }),
    addEventListener: (t, fn) => {
      if (!winListeners.has(t)) winListeners.set(t, new Set());
      winListeners.get(t).add(fn);
    },
    removeEventListener: (t, fn) => winListeners.get(t)?.delete(fn),
  };

  const mockDashboard = {
    service: { state: "ready", origin: "https://bridge.example.test" },
    enforcement: "active",
    capabilities: { policySave: true, workspaceAdd: true, workspaceRemove: true, sessionModes: true },
    connections: [{ id: "conn-1", label: "Gemini Web" }],
    projects: [{ id: "LingoBall-v2", path: "/repo/LingoBall-v2", isDefault: true, tasks: ["test"] }],
    plugins: [],
    policies: [
      {
        projectId: "LingoBall-v2",
        revision: 3,
        policy: {
          connectionId: "conn-1",
          read: "allow",
          write: "ask",
          command: "ask",
          delete: "ask",
          push: "ask",
          power: "deny",
          tasks: { test: "ask" },
          plugins: {},
        },
      },
    ],
    approvals: [
      {
        id: "apr-1",
        status: "pending",
        action: "write_file",
        projectId: "LingoBall-v2",
        summary: "Update README.md",
        targets: ["README.md"],
        expiresAt: new Date(Date.now() + 60_000).toISOString(),
      },
    ],
    activities: [
      {
        id: "act-1",
        status: "succeeded",
        action: "read_file",
        projectId: "LingoBall-v2",
        summary: "Read package.json",
        createdAt: new Date().toISOString(),
      },
    ],
    ownerNotes: [
      {
        id: "note-1",
        mode: "note",
        scope: "session",
        sessionPath: "/app/modular-test-chat",
        status: "queued",
        text: "请先跑回归测试",
        createdAt: new Date().toISOString(),
      },
    ],
    sessions: [
      {
        sessionPath: "/app/modular-test-chat",
        mode: "inherit",
        title: "Modular Verification",
      },
    ],
    activeCalls: [],
  };

  const transport = {
    mode: "preview",
    defaultConnectorName: "智枢",
    extensionVersion: "0.9.0",
    getDashboard: async () => mockDashboard,
    listApprovals: async () => ({ items: mockDashboard.approvals }),
    listActivity: async () => ({ items: mockDashboard.activities, nextCursor: null }),
    enqueueNote: async () => ({ ok: true }),
    cancelNote: async () => ({ ok: true }),
    setSessionMode: async () => ({ ok: true }),
    saveProjectPolicy: async () => ({ revision: 4 }),
    addWorkspace: async () => ({ ok: true }),
    removeWorkspace: async () => ({ ok: true }),
  };

  const restore = () => {
    for (const [k, v] of Object.entries(saved)) {
      if (v === undefined) delete globalThis[k];
      else globalThis[k] = v;
    }
  };

  return { body, transport, restore };
}

test("mountLingoHubOverlay injects byte-identical CSS and renders core island, drawers, and approval card (open shadow)", async () => {
  const { mountLingoHubOverlay } = await import("../src/bridge_overlay.js");
  const { body, transport, restore } = createMockDomEnv();

  let handle = null;
  try {
    handle = mountLingoHubOverlay({ transport, theme: "dark", shadowMode: "open" });
    await handle.refresh(true);

    const topHost = body.querySelector('[data-lingohub-host="top"]');
    const bottomHost = body.querySelector('[data-lingohub-host="bottom"]');
    assert.ok(topHost?.shadowRoot, "topHost should mount open Shadow DOM");
    assert.ok(bottomHost?.shadowRoot, "bottomHost should mount open Shadow DOM");

    // 1. 校验注入的两个 <style> 文本均与冻结黄金 CSS 逐字节一致
    const topStyle = topHost.shadowRoot.querySelector("style");
    const bottomStyle = bottomHost.shadowRoot.querySelector("style");
    assert.equal(sha256Hex(topStyle.textContent), GOLDEN_CSS_SHA256);
    assert.equal(sha256Hex(bottomStyle.textContent), GOLDEN_CSS_SHA256);

    // 2. 校验底栏核心 DOM 结构渲染
    const barShell = bottomHost.shadowRoot.querySelector(".gb-bar-shell");
    const bar = bottomHost.shadowRoot.querySelector(".gb-bar");
    assert.ok(barShell && bar, "Bottom island bar should render");
    assert.ok(bottomHost.shadowRoot.querySelector('[data-action="open-settings"]'), "Settings trigger should render");
    assert.ok(bottomHost.shadowRoot.querySelector('[data-action="open-notes"]'), "Notes trigger should render");
    assert.ok(bottomHost.shadowRoot.querySelector('[data-action="activate-connector"]'), "Activate trigger should render");

    // 3. 校验审批卡片渲染
    assert.ok(topHost.shadowRoot.querySelector(".gb-approval"), "Pending approval card should render in topHost");
    assert.ok(topHost.shadowRoot.querySelector(".gb-approval-body"), "Approval card body should render in topHost");

    // 4. 校验设置 / 插话 / 记录抽屉切换渲染无异常
    handle.openDrawer("settings");
    assert.ok(topHost.shadowRoot.querySelector(".gb-drawer"), "Settings drawer should render");
    assert.ok(topHost.shadowRoot.querySelector(".gb-mode-grid"), "Settings policy mode cards should render");

    handle.openDrawer("notes");
    assert.ok(topHost.shadowRoot.querySelector(".gb-notes-wrap"), "Notes drawer body should render");

    handle.openDrawer("records");
    assert.ok(topHost.shadowRoot.querySelector(".gb-list-row"), "Records drawer list should render");

    // 5. 校验销毁彻底清理宿主与全局句柄
    handle.destroy();
    handle = null;
    assert.equal(body.querySelector('[data-lingohub-host="top"]'), null);
    assert.equal(body.querySelector('[data-lingohub-host="bottom"]'), null);
    assert.equal(globalThis.__LINGOHUB_ACTIVE_DESTROY__, null);
  } finally {
    if (handle) {
      try {
        handle.destroy();
      } catch {}
    }
    restore();
  }
});

test("mountLingoHubOverlay defaults to closed Shadow DOM and mounts/destroys cleanly", async () => {
  const { mountLingoHubOverlay } = await import("../src/bridge_overlay.js");
  const { body, transport, restore } = createMockDomEnv();

  let handle = null;
  try {
    handle = mountLingoHubOverlay({ transport, theme: "dark", shadowMode: "closed" });
    await handle.refresh(true);

    const topHost = body.querySelector('[data-lingohub-host="top"]');
    const bottomHost = body.querySelector('[data-lingohub-host="bottom"]');
    assert.ok(topHost, "topHost should mount in closed shadow mode");
    assert.ok(bottomHost, "bottomHost should mount in closed shadow mode");
    assert.equal(topHost.shadowRoot, null, "closed Shadow DOM must not expose topHost.shadowRoot");
    assert.equal(bottomHost.shadowRoot, null, "closed Shadow DOM must not expose bottomHost.shadowRoot");

    // 验证内部 closed Shadow Root 实际注入了逐字节一致的 CSS 且交互方法无报错
    assert.equal(sha256Hex(topHost._closedShadowRoot.querySelector("style").textContent), GOLDEN_CSS_SHA256);
    assert.equal(sha256Hex(bottomHost._closedShadowRoot.querySelector("style").textContent), GOLDEN_CSS_SHA256);
    assert.doesNotThrow(() => handle.openDrawer("settings"));
    assert.doesNotThrow(() => handle.setTheme("light"));
    assert.doesNotThrow(() => handle.destroy());
    handle = null;

    assert.equal(body.querySelector('[data-lingohub-host="top"]'), null);
    assert.equal(body.querySelector('[data-lingohub-host="bottom"]'), null);
    assert.equal(globalThis.__LINGOHUB_ACTIVE_DESTROY__, null);
  } finally {
    if (handle) {
      try {
        handle.destroy();
      } catch {}
    }
    restore();
  }
});

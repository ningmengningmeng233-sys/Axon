import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  ALLOWED_NATIVE_OPS,
  sanitizeWorkflowAnswerPayload,
  sanitizeWorkflowCancelPayload,
} from "../src/api.js";
import { handleOperation, isAllowedSender } from "../src/background.js";
import {
  answerWorkflowChoice,
  cancelWorkflowChoice,
  getWorkflowState,
} from "../src/client.js";
import {
  ENHANCEMENTS_COLLAPSED_KEY,
  ENHANCEMENTS_STORAGE_KEY,
  createEnhancementsController,
  normalizeEnhancementsConfig,
  readEnhancementsConfig,
  writeEnhancementsConfig,
} from "../src/panel/panel_enhancements.js";
import { initPlanRadarSync } from "../src/plan_sync.js";
import {
  createProjectDockController,
  isForbiddenAutoClickTarget,
  normalizeEnhancements,
} from "../src/overlay/project_dock.js";
import { mergeProgressBySeq } from "../src/overlay/workflow_cards.js";

const EXT_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const GOLDEN_CSS_SHA256 = "f24ecfc0caada7df375ca71c7a77d0dc2445de567538b2c6c2cfe55401069585";

function sha256Hex(content) {
  return crypto.createHash("sha256").update(content, "utf8").digest("hex");
}

class TestElement {
  constructor(tagName) {
    this.tagName = String(tagName).toUpperCase();
    this.attrs = new Map();
    this.dataset = {};
    this.hidden = false;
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
    this.clickCount = 0;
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
    const root = new TestElement("#SHADOW");
    root.activeElement = null;
    if (mode === "open") this.shadowRoot = root;
    else {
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
  addEventListener(type, fn, opts) {
    if (opts?.signal?.aborted) return;
    if (!this._listeners.has(type)) this._listeners.set(type, new Set());
    this._listeners.get(type).add(fn);
    if (opts?.signal) {
      opts.signal.addEventListener("abort", () => {
        this._listeners.get(type)?.delete(fn);
      });
    }
  }
  removeEventListener(type, fn) {
    this._listeners.get(type)?.delete(fn);
  }
  dispatchEvent(ev) {
    const set = this._listeners.get(ev?.type);
    if (!set) return true;
    for (const fn of [...set]) {
      fn({ target: this, stopPropagation() {}, preventDefault() {}, ...ev });
    }
    return true;
  }
  click() {
    this.clickCount += 1;
    this.dispatchEvent({ type: "click", isTrusted: false });
  }
  matches(selector) {
    for (const part of String(selector).split(",").map((s) => s.trim()).filter(Boolean)) {
      if (part.startsWith(".")) {
        if (this.className.split(/\s+/).includes(part.slice(1))) return true;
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
      } else if (part.includes("[")) {
        const tag = part.slice(0, part.indexOf("[")).trim();
        const attrPart = part.slice(part.indexOf("["));
        if ((!tag || tag.toUpperCase() === this.tagName) && this.matches(attrPart)) return true;
      } else if (part === "*" || part.toUpperCase() === this.tagName) {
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

function createIsolationDomEnv({ emptyBody = false } = {}) {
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

  const docEl = new TestElement("html");
  const head = new TestElement("head");
  const body = new TestElement("body");
  docEl.append(head, body);

  if (!emptyBody) {
    const composer = new TestElement("div");
    composer.setAttribute("data-axon-composer", "1");
    body.append(composer);
  }

  const observerStats = { created: 0, active: 0, disconnected: 0, instances: [] };
  const docListeners = new Map();
  const winListeners = new Map();

  const memStorage = () => {
    const store = new Map();
    return {
      getItem: (k) => (store.has(k) ? store.get(k) : null),
      setItem: (k, v) => store.set(k, String(v)),
      removeItem: (k) => store.delete(k),
    };
  };

  globalThis.Element = TestElement;
  globalThis.Node = TestElement;
  globalThis.localStorage = memStorage();
  globalThis.sessionStorage = memStorage();
  globalThis.location = {
    pathname: "/app/wf-isolation-chat",
    href: "https://gemini.google.com/app/wf-isolation-chat",
    assign(p) {
      this.pathname = p;
    },
  };
  globalThis.MutationObserver = class {
    constructor(cb) {
      this._cb = cb;
      this._observing = false;
      observerStats.created += 1;
      observerStats.instances.push(this);
    }
    observe() {
      if (!this._observing) {
        this._observing = true;
        observerStats.active += 1;
      }
    }
    disconnect() {
      if (this._observing) {
        this._observing = false;
        observerStats.active -= 1;
        observerStats.disconnected += 1;
      }
    }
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
    createElement: (tag) => new TestElement(tag),
    createElementNS: (_ns, tag) => new TestElement(tag),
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

  const restore = () => {
    for (const [k, v] of Object.entries(saved)) {
      if (v === undefined) delete globalThis[k];
      else globalThis[k] = v;
    }
  };

  return { body, observerStats, restore };
}

test("api.js & client.js whitelist workflow ops and reject malformed or approval-bypass fields", async () => {
  assert.equal(ALLOWED_NATIVE_OPS.has("workflow.get"), true);
  assert.equal(ALLOWED_NATIVE_OPS.has("workflow.answer"), true);
  assert.equal(ALLOWED_NATIVE_OPS.has("workflow.cancel"), true);

  const cleanAns = sanitizeWorkflowAnswerPayload({
    choiceId: "ch-abc_123",
    version: 2,
    selectedValues: ["vite", "vite", "ts"],
    customText: "  keep minimal  ",
    ignoredUnknown: "should-be-stripped",
  });
  assert.deepEqual(cleanAns, {
    choiceId: "ch-abc_123",
    version: 2,
    selectedValues: ["vite", "ts"],
    customText: "keep minimal",
  });

  // Forbidden approval bypass fields must throw immediately
  for (const key of [
    "decision",
    "approvalId",
    "allow_once",
    "allow_all",
    "bypassApproval",
    "grantScope",
    "workspaceGrant",
    "policy",
    "override",
  ]) {
    assert.throws(
      () =>
        sanitizeWorkflowAnswerPayload({
          choiceId: "ch-1",
          version: 1,
          selectedValues: ["a"],
          [key]: "allow_all",
        }),
      (err) => err?.code === "forbidden_field",
      `Expected forbidden field ${key} to be rejected`
    );
  }

  // Invalid choiceId, version, length limits
  assert.throws(() => sanitizeWorkflowAnswerPayload({ choiceId: "", version: 1, selectedValues: ["a"] }), {
    code: "invalid_payload",
  });
  assert.throws(() => sanitizeWorkflowAnswerPayload({ choiceId: "bad id!", version: 1, selectedValues: ["a"] }), {
    code: "invalid_payload",
  });
  assert.throws(() => sanitizeWorkflowAnswerPayload({ choiceId: "ch-1", version: -1, selectedValues: ["a"] }), {
    code: "invalid_payload",
  });
  assert.throws(() => sanitizeWorkflowAnswerPayload({ choiceId: "ch-1", version: true, selectedValues: ["a"] }), {
    code: "invalid_payload",
  });
  assert.throws(
    () =>
      sanitizeWorkflowAnswerPayload({
        choiceId: "ch-1",
        version: 1,
        selectedValues: ["x".repeat(241)],
      }),
    { code: "invalid_payload" }
  );
  assert.throws(
    () =>
      sanitizeWorkflowAnswerPayload({
        choiceId: "ch-1",
        version: 1,
        selectedValues: Array.from({ length: 17 }, (_, i) => `opt-${i}`),
      }),
    { code: "invalid_payload" }
  );
  assert.throws(
    () =>
      sanitizeWorkflowAnswerPayload({
        choiceId: "ch-1",
        version: 1,
        selectedValues: [],
        customText: "y".repeat(1001),
      }),
    { code: "invalid_payload" }
  );
  assert.throws(() => sanitizeWorkflowAnswerPayload({ choiceId: "ch-1", version: 1, selectedValues: [] }), {
    code: "invalid_payload",
  });

  assert.deepEqual(sanitizeWorkflowCancelPayload("ch-cancel-1"), { choiceId: "ch-cancel-1" });
  assert.throws(() => sanitizeWorkflowCancelPayload({ choiceId: "ch-1", decision: "allow_once" }), {
    code: "forbidden_field",
  });

  // Preview client.js methods work cleanly & enforce validation
  const wf = await getWorkflowState();
  assert.deepEqual(wf, { progress: null, choices: [] });
  const ansRes = await answerWorkflowChoice({ choiceId: "ch-preview", version: 0, selectedValues: ["dark"] });
  assert.equal(ansRes.ok, true);
  assert.equal(ansRes.choiceId, "ch-preview");
  const canRes = await cancelWorkflowChoice("ch-preview");
  assert.equal(canRes.ok, true);
  await assert.rejects(
    () => answerWorkflowChoice({ choiceId: "ch-1", version: 0, selectedValues: ["a"], decision: "allow_all" }),
    (err) => err?.code === "forbidden_field"
  );

  // background.js rejects forbidden fields on workflow.answer and blocks non-Gemini origins
  await assert.rejects(
    () =>
      handleOperation({
        op: "workflow.answer",
        choiceId: "ch-1",
        version: 1,
        selectedValues: ["a"],
        bypassApproval: true,
      }),
    (err) => err?.code === "forbidden_field"
  );
  const runtime = { id: "ext-id", getURL: (p = "") => `chrome-extension://ext-id/${p}` };
  assert.equal(
    isAllowedSender({ id: "ext-id", frameId: 0, url: "https://gemini.google.com/app/1" }, { op: "workflow.get" }, runtime),
    true
  );
  assert.equal(
    isAllowedSender({ id: "ext-id", frameId: 0, url: "https://evil.example.com/" }, { op: "workflow.get" }, runtime),
    false
  );
});

test("fault injection: project_dock init crash never impacts approval card, notes, or bound_plan_sites sync", async () => {
  const { mountAxonOverlay } = await import("../src/bridge_overlay.js");
  const { body, restore } = createIsolationDomEnv();

  const decided = [];
  let handle = null;
  try {
    const transport = {
      mode: "extension",
      getDashboard: async () => ({
        service: { state: "ready" },
        enforcement: "active",
        projects: [{ id: "demo", path: "/repo/demo", isDefault: true, tasks: [] }],
        connections: [{ id: "c1", label: "Axon" }],
        policies: [],
        pendingCount: 1,
        activeCalls: [],
        lastToolCall: null,
        ownerNotes: [],
      }),
      listApprovals: async () => ({
        items: [
          {
            id: "apr-iso-1",
            status: "pending",
            action: "write_file",
            projectId: "demo",
            targets: ["README.md"],
            expiresAt: new Date(Date.now() + 60_000).toISOString(),
          },
        ],
      }),
      decideApproval: async (id, decision) => {
        decided.push({ id, decision });
        return { id, status: "running" };
      },
    };

    // Inject synchronous crash in project_dock initialization
    handle = mountAxonOverlay({
      transport,
      theme: "dark",
      createProjectDock: () => {
        throw new Error("injected_project_dock_init_crash");
      },
    });
    await handle.refresh(true);

    const topHost = body.querySelector('[data-axon-host="top"]');
    const bottomHost = body.querySelector('[data-axon-host="bottom"]');
    assert.ok(topHost && bottomHost, "Overlay hosts must still mount when project_dock crashes");
    assert.equal(topHost.shadowRoot, null, "Must remain closed Shadow DOM");

    // Verify golden overlay.css SHA-256 is untouched AND workflow style is injected separately
    const styles = topHost._closedShadowRoot.querySelectorAll("style");
    assert.equal(styles.length, 2, "topShadow should contain golden overlay.css style + workflow style");
    assert.equal(sha256Hex(styles[0].textContent), GOLDEN_CSS_SHA256);
    assert.equal(styles[1].getAttribute("data-axon-workflow-style"), "1");

    // Approval card works 100%
    const allowBtn = topHost._closedShadowRoot.querySelector(".gb-btn-primary");
    assert.ok(allowBtn, "Approval button must render despite project_dock crash");
    allowBtn.dispatchEvent({ type: "click", isTrusted: true });
    await new Promise((r) => setTimeout(r, 10));
    assert.deepEqual(decided, [{ id: "apr-iso-1", decision: "allow_once" }]);

    // Notes drawer still works 100%
    handle.openDrawer("notes");
    assert.ok(topHost._closedShadowRoot.querySelector(".gb-notes-wrap"), "Notes drawer must still render");

    // bound_plan_sites quota sync stays 100% healthy in parallel
    const storeMap = new Map();
    const mockExt = {
      storage: {
        local: {
          async get(keys) {
            const list = Array.isArray(keys) ? keys : [keys];
            const out = {};
            for (const k of list) if (storeMap.has(k)) out[k] = structuredClone(storeMap.get(k));
            return out;
          },
          async set(obj) {
            for (const [k, v] of Object.entries(obj)) storeMap.set(k, structuredClone(v));
          },
        },
      },
      alarms: {
        async get() {
          return null;
        },
        create() {},
        async clear() {
          return true;
        },
        onAlarm: { addListener() {} },
      },
      tabs: { query: async () => [] },
      permissions: { contains: async () => true },
      runtime: { onInstalled: { addListener() {} }, onStartup: { addListener() {} } },
    };
    const radar = initPlanRadarSync(mockExt);
    await radar.bindSite({
      id: "webplan-demo",
      origin: "https://relay.example.com",
      consoleUrl: "https://relay.example.com/billing",
      label: "Demo Relay",
    });
    const sites = await radar.listBoundSites();
    assert.equal(sites.length, 1);
    assert.equal(sites[0].origin, "https://relay.example.com");
  } finally {
    handle?.destroy();
    restore();
  }
});

test("workflow_cards enforces monotonic seq, non-approval badge, isTrusted gate, and double-click dedup", async () => {
  const { mountAxonOverlay } = await import("../src/bridge_overlay.js");
  const { body, restore } = createIsolationDomEnv();

  // 1. Unit check for monotonic seq merge & 12-step cap
  const p5 = mergeProgressBySeq(null, {
    seq: 5,
    title: "Refactor",
    focus: "Running step 2",
    steps: Array.from({ length: 15 }, (_, i) => ({ title: `Step ${i + 1}`, status: i === 0 ? "done" : "pending" })),
  });
  assert.equal(p5?.seq, 5);
  assert.equal(p5?.steps.length, 12, "Steps must be capped at 12");
  const p3Ignored = mergeProgressBySeq(p5, {
    seq: 3,
    title: "Stale",
    steps: [{ title: "Old step", status: "pending" }],
  });
  assert.equal(p3Ignored?.seq, 5, "Lower seq must never overwrite higher seq");
  assert.equal(p3Ignored?.title, "Refactor");

  // 2. End-to-end overlay workflow card checks
  const answerCalls = [];
  const cancelCalls = [];
  let resolveFirstAnswer;
  let workflowPayload = {
    progress: {
      seq: 2,
      title: "Build Plan",
      focus: "Checking modules",
      steps: [
        { title: "Split panel", status: "done" },
        { title: "Add workflow card", status: "in_progress" },
      ],
    },
    choices: [
      {
        choiceId: "choice-pref-1",
        version: 4,
        title: "UI Style",
        question: "Pick preferred layout density",
        options: ["Compact", "Comfortable"],
        multiSelect: false,
        allowCustom: true,
        status: "pending",
      },
    ],
  };

  let handle = null;
  try {
    const transport = {
      mode: "extension",
      getDashboard: async () => ({
        service: { state: "ready" },
        enforcement: "active",
        projects: [],
        connections: [],
        policies: [],
        pendingCount: 0,
        activeCalls: [],
        lastToolCall: null,
      }),
      listApprovals: async () => ({ items: [] }),
      getWorkflowState: async () => structuredClone(workflowPayload),
      answerWorkflowChoice: (payload) => {
        answerCalls.push(payload);
        return new Promise((resolve) => {
          resolveFirstAnswer = () => resolve({ ok: true });
        });
      },
      cancelWorkflowChoice: async (id) => {
        cancelCalls.push(id);
        return { ok: true };
      },
    };

    handle = mountAxonOverlay({ transport, theme: "dark" });
    await handle.refresh(true);

    const topShadow = body.querySelector('[data-axon-host="top"]')._closedShadowRoot;
    const progCard = topShadow.querySelector('[data-axon-workflow-progress="1"]');
    assert.ok(progCard, "Progress card should render");
    assert.equal(progCard.getAttribute("data-seq"), "2");

    const choiceCard = topShadow.querySelector('[data-axon-workflow-choice="choice-pref-1"]');
    assert.ok(choiceCard, "Choice card should render");
    const badge = choiceCard.querySelector('[data-axon-non-approval-badge="1"]');
    assert.ok(badge, "Non-approval badge must be visible");
    assert.ok(
      badge.textContent.includes("非审批") || badge.textContent.includes("Not Approval"),
      `Unexpected badge text: ${badge.textContent}`
    );

    const optCompact = choiceCard.querySelector('[data-axon-wf-option="Compact"]');
    const submitBtn = choiceCard.querySelector('[data-axon-wf-action="submit-choice"]');
    const cancelBtn = choiceCard.querySelector('[data-axon-wf-action="cancel-choice"]');
    assert.ok(optCompact && submitBtn && cancelBtn);

    // Synthetic clicks (isTrusted === false) MUST be rejected
    optCompact.dispatchEvent({ type: "click", isTrusted: false });
    submitBtn.dispatchEvent({ type: "click", isTrusted: false });
    cancelBtn.dispatchEvent({ type: "click", isTrusted: false });
    assert.equal(optCompact.getAttribute("aria-pressed"), "false", "Untrusted option click must be ignored");
    assert.equal(answerCalls.length, 0, "Untrusted submit click must be rejected");
    assert.equal(cancelCalls.length, 0, "Untrusted cancel click must be rejected");

    // Trusted option selection
    optCompact.dispatchEvent({ type: "click", isTrusted: true });
    const refreshedCard = topShadow.querySelector('[data-axon-workflow-choice="choice-pref-1"]');
    const refreshedOpt = refreshedCard.querySelector('[data-axon-wf-option="Compact"]');
    const refreshedSubmit = refreshedCard.querySelector('[data-axon-wf-action="submit-choice"]');
    assert.equal(refreshedOpt.getAttribute("aria-pressed"), "true");

    // Rapid double-click on submit button sends ONLY 1 request and disables button in-flight
    refreshedSubmit.dispatchEvent({ type: "click", isTrusted: true });
    const inFlightSubmit = topShadow.querySelector('[data-axon-wf-action="submit-choice"]');
    assert.equal(inFlightSubmit.disabled, true, "Submit button must disable while request is in-flight");
    inFlightSubmit.dispatchEvent({ type: "click", isTrusted: true });
    refreshedSubmit.dispatchEvent({ type: "click", isTrusted: true });

    assert.equal(answerCalls.length, 1, "Double-click must send only 1 answerWorkflowChoice request");
    assert.deepEqual(answerCalls[0], {
      choiceId: "choice-pref-1",
      version: 4,
      selectedValues: ["Compact"],
    });

    resolveFirstAnswer();
    await new Promise((r) => setTimeout(r, 15));
    assert.equal(
      topShadow.querySelector('[data-axon-workflow-choice="choice-pref-1"]'),
      null,
      "Answered choice card should be removed"
    );
  } finally {
    handle?.destroy();
    restore();
  }
});

test("project_dock defaults off, prevents duplicate listeners on SPA remount, never clicks approvals, and survives missing DOM", async () => {
  const { body, observerStats, restore } = createIsolationDomEnv({ emptyBody: true });

  // Add decoy approval / confirmation buttons to page body
  const consentCard = new TestElement("remy-confirmation-card-v2");
  const allowBtn = new TestElement("button");
  allowBtn.setAttribute("role", "menuitem");
  allowBtn.textContent = "允许一次";
  const approveBtn = new TestElement("button");
  approveBtn.setAttribute("role", "option");
  approveBtn.textContent = "Approve";
  consentCard.append(allowBtn, approveBtn);
  body.append(consentCard);

  assert.equal(isForbiddenAutoClickTarget(allowBtn), true);
  assert.equal(isForbiddenAutoClickTarget(approveBtn), true);
  assert.deepEqual(normalizeEnhancements(null), { projectDockEnabled: false, autoTaskModeEnabled: false });

  let changeListener = null;
  let currentCfg = { projectDockEnabled: false, autoTaskModeEnabled: false };
  const topShadow = new TestElement("#SHADOW");

  const ctx = {
    state: {
      theme: "dark",
      dashboard: { projects: [{ id: "axon-repo" }] },
    },
    topShadow,
    isTrustedClick: (ev) => ev?.isTrusted === true,
    transport: {
      getEnhancements: async () => ({ ...currentCfg }),
      onEnhancementsChange: (fn) => {
        changeListener = fn;
        return () => {
          changeListener = null;
        };
      },
    },
  };

  let controller = null;
  try {
    controller = createProjectDockController(ctx);
    await new Promise((r) => setTimeout(r, 10));

    // Default off: no dock rendered, no observer active
    assert.equal(controller.getStatus().config.projectDockEnabled, false);
    assert.equal(controller.getStatus().config.autoTaskModeEnabled, false);
    assert.equal(observerStats.active, 0, "Default-off project_dock must not start MutationObserver");
    assert.equal(topShadow.querySelector('[data-axon-project-dock="1"]'), null);

    // Enable both switches across repeated SPA remounts -> zero duplicate observers or listeners
    for (let i = 0; i < 4; i++) {
      changeListener({ projectDockEnabled: true, autoTaskModeEnabled: true });
    }
    assert.equal(observerStats.active, 1, "Repeated re-mount must tear down old observer and keep exactly 1 active");
    assert.equal(allowBtn.clickCount, 0, "Auto task mode must NEVER click confirmation button");
    assert.equal(approveBtn.clickCount, 0, "Auto task mode must NEVER click approval button");

    // Repeated route changes with missing mode selector silently self-disable without crashing
    controller.onRouteChange("/app/chat-a");
    controller.onRouteChange("/app/chat-b");
    controller.onRouteChange("/app/chat-c");
    assert.ok(controller.getStatus().autoDisabledReason, "Missing selector should silently self-disable auto task mode");
    assert.equal(controller.getStatus().faulted, false);

    // Toggle collapse button fires cleanly once per trusted click (no duplicate listeners)
    const collapseBtn = topShadow.querySelector('[data-axon-pd-action="toggle-collapse"]');
    assert.ok(collapseBtn);
    collapseBtn.dispatchEvent({ type: "click", isTrusted: false });
    assert.equal(topShadow.querySelector(".axon-pd-dock").getAttribute("data-collapsed"), "false");
    collapseBtn.dispatchEvent({ type: "click", isTrusted: true });
    assert.equal(topShadow.querySelector(".axon-pd-dock").getAttribute("data-collapsed"), "true");

    // Destroy cleans up observer and DOM
    controller.destroy();
    controller = null;
    assert.equal(observerStats.active, 0, "destroy() must disconnect MutationObserver");
    assert.equal(topShadow.querySelector('[data-axon-project-dock="1"]'), null);
  } finally {
    controller?.destroy();
    restore();
  }
});

test("panel_enhancements storage defaults off and panel split files all stay <= 900 lines", async () => {
  const store = new Map();
  const mockExt = {
    storage: {
      local: {
        get(keys, cb) {
          const out = {};
          for (const k of keys) if (store.has(k)) out[k] = structuredClone(store.get(k));
          cb(out);
        },
        set(obj, cb) {
          for (const [k, v] of Object.entries(obj)) store.set(k, structuredClone(v));
          cb();
        },
      },
    },
  };

  assert.deepEqual(normalizeEnhancementsConfig(undefined), {
    projectDockEnabled: false,
    autoTaskModeEnabled: false,
  });
  const initCfg = await readEnhancementsConfig(mockExt);
  assert.deepEqual(initCfg, { projectDockEnabled: false, autoTaskModeEnabled: false });

  await writeEnhancementsConfig({ projectDockEnabled: true, autoTaskModeEnabled: false }, mockExt);
  assert.deepEqual(store.get(ENHANCEMENTS_STORAGE_KEY), {
    projectDockEnabled: true,
    autoTaskModeEnabled: false,
  });

  const panelFiles = [
    path.join(EXT_DIR, "src", "panel.js"),
    ...fs
      .readdirSync(path.join(EXT_DIR, "src", "panel"))
      .filter((f) => f.endsWith(".js"))
      .map((f) => path.join(EXT_DIR, "src", "panel", f)),
  ];
  assert.ok(panelFiles.length >= 5, "Expected split panel submodules under src/panel/");
  for (const full of panelFiles) {
    const lines = fs.readFileSync(full, "utf8").split(/\r?\n/).length;
    assert.ok(lines <= 900, `${path.basename(full)} exceeds 900 lines (${lines})`);
  }
});

test("panel_enhancements defaults expanded with switches off and persists manual collapse state", async () => {
  const { body, restore } = createIsolationDomEnv({ emptyBody: true });

  const mountAnchor = (targetBody) => {
    const anchor = new TestElement("section");
    anchor.id = "plan-sync-card";
    anchor.insertAdjacentElement = (position, el) => {
      assert.equal(position, "afterend");
      const idx = targetBody.children.indexOf(anchor);
      if (el.parentElement) el.remove();
      el.parentElement = targetBody;
      targetBody.children.splice(idx + 1, 0, el);
      return el;
    };
    targetBody.append(anchor);
    return anchor;
  };

  const resetDom = (targetBody) => {
    targetBody.replaceChildren();
    mountAnchor(targetBody);
  };

  try {
    // 1. Fresh open: expanded by default, both switches remain false
    resetDom(body);
    const state = {
      enhancementsConfig: { projectDockEnabled: false, autoTaskModeEnabled: false },
    };
    const ctrl1 = createEnhancementsController({ state, showToast: () => {} });
    ctrl1.setupEnhancementsControls();
    await new Promise((r) => setTimeout(r, 5));

    const card1 = globalThis.document.getElementById("axon-enhancements-card");
    const body1 = globalThis.document.getElementById("axon-enhancements-body");
    const trigger1 = globalThis.document.getElementById("axon-enhancements-collapse");
    const label1 = globalThis.document.getElementById("axon-enhancements-collapse-label");
    const dock1 = globalThis.document.getElementById("axon-enh-project-dock");
    const task1 = globalThis.document.getElementById("axon-enh-auto-task");
    assert.ok(card1 && body1 && trigger1 && label1 && dock1 && task1);
    assert.equal(card1.dataset.collapsed, "false");
    assert.equal(body1.hidden, false);
    assert.equal(trigger1.getAttribute("aria-expanded"), "true");
    assert.equal(dock1.checked, false);
    assert.equal(task1.checked, false);
    assert.equal(globalThis.localStorage.getItem(ENHANCEMENTS_COLLAPSED_KEY), null);

    // 2. Manual collapse writes '1'
    trigger1.click();
    assert.equal(card1.dataset.collapsed, "true");
    assert.equal(body1.hidden, true);
    assert.equal(trigger1.getAttribute("aria-expanded"), "false");
    assert.equal(globalThis.localStorage.getItem(ENHANCEMENTS_COLLAPSED_KEY), "1");

    // 3. Reload keeps collapsed state while switches stay false
    resetDom(body);
    const ctrl2 = createEnhancementsController({ state, showToast: () => {} });
    ctrl2.setupEnhancementsControls();
    await new Promise((r) => setTimeout(r, 5));

    const card2 = globalThis.document.getElementById("axon-enhancements-card");
    const body2 = globalThis.document.getElementById("axon-enhancements-body");
    const trigger2 = globalThis.document.getElementById("axon-enhancements-collapse");
    const label2 = globalThis.document.getElementById("axon-enhancements-collapse-label");
    assert.equal(card2.dataset.collapsed, "true");
    assert.equal(body2.hidden, true);
    assert.equal(trigger2.getAttribute("aria-expanded"), "false");
    assert.equal(globalThis.document.getElementById("axon-enh-project-dock").checked, false);
    assert.equal(globalThis.document.getElementById("axon-enh-auto-task").checked, false);

    // 4. Re-expand via collapse label writes '0' and survives reload
    label2.click();
    assert.equal(card2.dataset.collapsed, "false");
    assert.equal(body2.hidden, false);
    assert.equal(trigger2.getAttribute("aria-expanded"), "true");
    assert.equal(globalThis.localStorage.getItem(ENHANCEMENTS_COLLAPSED_KEY), "0");

    resetDom(body);
    const ctrl3 = createEnhancementsController({ state, showToast: () => {} });
    ctrl3.setupEnhancementsControls();
    await new Promise((r) => setTimeout(r, 5));
    assert.equal(globalThis.document.getElementById("axon-enhancements-card").dataset.collapsed, "false");
    assert.equal(globalThis.document.getElementById("axon-enhancements-body").hidden, false);

    // 5. Restricted localStorage falls back safely to expanded without throwing
    globalThis.localStorage = {
      getItem() {
        throw new Error("SecurityError");
      },
      setItem() {
        throw new Error("SecurityError");
      },
    };
    resetDom(body);
    const ctrl4 = createEnhancementsController({ state, showToast: () => {} });
    ctrl4.setupEnhancementsControls();
    await new Promise((r) => setTimeout(r, 5));
    const card4 = globalThis.document.getElementById("axon-enhancements-card");
    const body4 = globalThis.document.getElementById("axon-enhancements-body");
    assert.equal(card4.dataset.collapsed, "false");
    assert.equal(body4.hidden, false);
    globalThis.document.getElementById("axon-enhancements-collapse").click();
    assert.equal(card4.dataset.collapsed, "true");
    assert.equal(body4.hidden, true);
  } finally {
    restore();
  }
});

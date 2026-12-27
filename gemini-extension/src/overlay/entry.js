// @ts-check
/// <reference path="./overlay.d.ts" />
// 页内控制台主入口：聚合导出所有公共 API，挂载 closed Shadow DOM 并协调各业务模块

import { loadCachedLangPref, onLangChange, t as tr } from "../i18n.js";
import { el, formatRemaining } from "../renderers.js";
import { createApprovalCardController } from "./approval_card.js";
import {
  BUILTIN_GEMINI_APPS,
  activateGeminiConnector,
  deactivateGeminiConnector,
  extractConnectorMenuCandidates,
  fillChatTicketDraft,
  findComposerEditor,
  hasConnectorMentionInEditor,
  isNonConnectorMenuText,
  normalizeConnectorName,
  parseMentionMenuItem,
} from "./connector_editor.js";
import {
  createDomProbeController,
  extractRevealableLocalPath,
  isBridgeConsentCard,
  isCodeInModelReply,
  pickAutoWebConsentButton,
} from "./dom_probe.js";
import { createDrawerViewsController } from "./drawer_views.js";
import { compareReleaseVersions, isEditableElement } from "./icons_and_utils.js";
import { createInterjectQueue } from "./interject_queue.js";
import { createIslandBarController } from "./island_bar.js";
import rawOverlayCss from "./overlay.css";
import { CONSENT_CARD_SELECTOR, MAX_INSTANT_CONSENT_CHECKS, createOverlayBus, createOverlayState } from "./overlay_bus.js";
import { createPolicyController } from "./policy.js";
import { PROJECT_DOCK_CSS, createProjectDockController } from "./project_dock.js";
import { createSessionSyncBridge } from "./session_sync_bridge.js";
import { WORKFLOW_CARD_CSS, createWorkflowCardsController } from "./workflow_cards.js";

// 保持注入 <style> 的文本与 HEAD 原文件内联 OVERLAY_CSS 逐字节一致（overlay.css 自身已保留精确前导换行与 LF 行尾）
const OVERLAY_CSS = rawOverlayCss.replace(/\r\n/g, "\n");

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
  parseMentionMenuItem,
  pickAutoWebConsentButton,
};

/**
 * 挂载智枢页内嵌入式控制台。
 * @param {{
 *   transport: OverlayTransport,
 *   theme?: string,
 *   shadowMode?: "closed" | "open",
 *   createWorkflowCards?: (ctx: OverlayContext) => WorkflowCardsController,
 *   createProjectDock?: (ctx: OverlayContext) => ProjectDockController,
 * }} options
 */
export function mountAxonOverlay({
  transport,
  theme = "dark",
  shadowMode = "closed",
  createWorkflowCards = createWorkflowCardsController,
  createProjectDock = createProjectDockController,
}) {
  /** @param {Event | null | undefined} event */
  const isTrustedClick = (event) => transport?.mode !== "extension" || event?.isTrusted === true;
  const effectiveShadowMode = transport?.mode === "extension" ? "closed" : shadowMode;
  const bus = createOverlayBus();
  const state = createOverlayState(theme);

  let destroyed = false;
  let islandHovered = false;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let toastTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let countdownTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let updateCheckTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let islandHoverTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let liveTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let mutateTimer = null;
  let pendingVisibleRescan = false;

  let hijackStyle = document.getElementById("axon-hijack-style");
  if (!hijackStyle) {
    hijackStyle = document.createElement("style");
    hijackStyle.id = "axon-hijack-style";
    hijackStyle.textContent =
      '[data-gb-hijacked="1"]{display:none !important;}' +
      '[data-gb-hijacked="clicking"]{position:fixed !important;left:-9999px !important;top:-9999px !important;opacity:0 !important;pointer-events:none !important;}' +
      '[data-gb-chat-scroller="1"]::after{content:"";display:block;width:100%;height:var(--gb-chat-clearance,0px);flex:0 0 auto;pointer-events:none;}' +
      '[data-gb-activating-mention="1"] .cdk-overlay-container,[data-gb-activating-mention="1"] .cdk-overlay-pane,[data-gb-activating-mention="1"] [role="menu"],[data-gb-activating-mention="1"] [role="listbox"]{opacity:0 !important;pointer-events:none !important;transition:none !important;animation:none !important;}' +
      '.gb-path-reveal-btn{display:inline-flex;align-items:center;justify-content:center;vertical-align:middle;width:19px;height:19px;margin:0 2px 0 4px;padding:0;border-radius:5px;border:1px solid color-mix(in srgb,currentColor 18%,transparent);background:color-mix(in srgb,currentColor 7%,transparent);color:inherit;opacity:.68;cursor:pointer;line-height:1;transition:opacity .15s ease,background-color .15s ease,border-color .15s ease,color .15s ease,transform .12s ease;}' +
      '.gb-path-reveal-btn:hover{opacity:1;color:#3367e8;border-color:rgba(51,103,232,.48);background:rgba(51,103,232,.14);}' +
      '.gb-path-reveal-btn:active{transform:scale(.94);}' +
      '.gb-path-reveal-btn[data-state="busy"]{opacity:.48;cursor:wait;}' +
      '.gb-path-reveal-btn[data-state="ok"]{opacity:1;color:#1ea362;border-color:rgba(30,163,98,.48);background:rgba(30,163,98,.14);}' +
      '.gb-path-reveal-btn[data-state="error"]{opacity:1;color:#d93829;border-color:rgba(217,56,41,.48);background:rgba(217,56,41,.14);}' +
      '.gb-path-reveal-toast{position:fixed;z-index:2147483645;max-width:340px;padding:6px 10px;border-radius:8px;font-size:12px;line-height:1.4;font-family:system-ui,-apple-system,sans-serif;color:#fff;background:rgba(20,24,33,.92);border:1px solid rgba(255,255,255,.14);box-shadow:0 8px 24px rgba(0,0,0,.28);pointer-events:none;}' +
      '.gb-path-reveal-toast[data-tone="error"]{background:rgba(166,34,26,.95);border-color:rgba(255,180,170,.3);}';
    (document.head || document.documentElement).append(hijackStyle);
  }

  const prevDestroy = globalThis.__AXON_ACTIVE_DESTROY__;
  if (typeof prevDestroy === "function") {
    try {
      prevDestroy();
    } catch {}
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
  workflowStyle.textContent = `${WORKFLOW_CARD_CSS}\n${PROJECT_DOCK_CSS}`;
  const bottomStyle = document.createElement("style");
  bottomStyle.textContent = OVERLAY_CSS;

  const topRoot = el("div", { class: "gb-root", "data-theme": state.theme });
  const bottomRoot = el("div", { class: "gb-root", "data-theme": state.theme });
  const particleLayer = el("div", { class: "gb-particle-layer", "aria-hidden": "true" });

  // 保持 topStyle 位于首位（overlay.css 黄金哈希冻结契约），workflow 附加样式独立紧随其后
  topShadow.append(topStyle, workflowStyle, topRoot);
  bottomShadow.append(bottomStyle, bottomRoot);

  /** @param {Element} rootNode */
  const isolateEditableKeys = (rootNode) => {
    if (!rootNode?.addEventListener) return;
    /** @param {Event} ev */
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

  const ctx = /** @type {OverlayContext} */ ({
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
      }, 3000);
    },
    /** @param {string} nextTheme */
    setTheme(nextTheme) {
      state.theme = nextTheme;
      topRoot.setAttribute("data-theme", nextTheme);
      bottomRoot.setAttribute("data-theme", nextTheme);
      try {
        projectDock?.setTheme(nextTheme);
      } catch {}
    },
    renderTop: () => renderTop(),
    renderBottom: (/** @type {boolean} */ skipSync = false) => island.renderBottom(skipSync),
    renderAll: () => renderAll(),
  });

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
    resetHomeDraftKey: sessionSync.resetHomeDraftKey,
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
    isTypingInNoteInput: interject.isTypingInNoteInput,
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
    closeDrawerWithSmoothIsland: island.closeDrawerWithSmoothIsland,
  });

  // 故障隔离初始化：工作流卡片与默认关闭的项目栏各自独立 try/catch，单点故障绝不波及审批/便签/主控制台
  /** @type {WorkflowCardsController | null} */
  let workflowCards = null;
  try {
    workflowCards = createWorkflowCards(ctx);
  } catch {
    workflowCards = null;
  }

  /** @type {ProjectDockController | null} */
  let projectDock = null;
  try {
    projectDock = createProjectDock(ctx);
  } catch {
    projectDock = null;
  }

  function renderTop() {
    const rootNode = /** @type {ShadowRoot | Document | null} */ (topRoot.getRootNode?.());
    const activeEl = /** @type {(HTMLElement & { selectionStart?: number | null, selectionEnd?: number | null }) | null} */ (rootNode?.activeElement ?? null);
    const keepNoteFocus = activeEl?.getAttribute?.("data-gb-note-input") === "1";
    const activeDataField = !keepNoteFocus ? activeEl?.getAttribute?.("data-field") : "";
    const keepFieldSelector = keepNoteFocus
      ? '[data-gb-note-input="1"]'
      : activeDataField && /^[a-zA-Z0-9_-]+$/.test(activeDataField)
        ? `[data-field="${activeDataField}"]`
        : "";
    const selStart = keepFieldSelector ? activeEl.selectionStart : null;
    const selEnd = keepFieldSelector ? activeEl.selectionEnd : null;

    const stack = el("div", { class: "gb-stack" });
    if (state.toast) {
      stack.append(el("div", { class: "gb-toast", "data-tone": state.toast.tone, text: state.toast.text }));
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
      } catch {}
    }

    if (
      keepNoteFocus &&
      state.drawerTab === "notes" &&
      !state.noteSubmitting &&
      !state.toast &&
      !pickerNode &&
      !approvalNode &&
      !stack.querySelector(".gb-web-card")
    ) {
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
      const nextInput = /** @type {(HTMLInputElement | HTMLTextAreaElement) | null} */ (topRoot.querySelector(keepFieldSelector));
      if (nextInput && !nextInput.disabled) {
        nextInput.focus?.();
        if (selStart !== null && selEnd !== null && typeof nextInput.setSelectionRange === "function") {
          try {
            nextInput.setSelectionRange(selStart, selEnd);
          } catch {}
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
    } catch {}
  }

  const unsubLangChange = onLangChange(() => {
    if (!destroyed) renderAll();
  });
  if (transport.mode === "extension") {
    loadCachedLangPref().then(() => {
      if (!destroyed) renderAll();
    });
  }

  /** @type {(() => void) | null} */
  let unsubSkipStorage = null;
  if (typeof transport.getSkipWebConsent === "function") {
    Promise.resolve(transport.getSkipWebConsent())
      .then((enabled) => {
        if (destroyed) return;
        const nextVal = Boolean(enabled);
        if (nextVal !== state.skipWebConsent) {
          state.skipWebConsent = nextVal;
          if (nextVal) state.handledFingerprints.clear();
          renderTop();
          domProbe.scanWebConsent();
        }
      })
      .catch(() => {});
  } else if (transport.mode !== "extension") {
    try {
      state.skipWebConsent = localStorage.getItem("axon_web_bridge_skip_web_consent_v2") === "1";
    } catch {}
  }
  if (typeof transport.onSkipWebConsentChange === "function") {
    unsubSkipStorage = transport.onSkipWebConsentChange((/** @type {unknown} */ nextVal) => {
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

  /** @type {(() => void) | null} */
  let unsubConnectorStorage = null;
  if (typeof transport.getConnectorName === "function") {
    Promise.resolve(transport.getConnectorName())
      .then((saved) => {
        if (destroyed) return;
        const raw = normalizeConnectorName(saved);
        const cleaned = isNonConnectorMenuText(raw) ? "" : raw;
        if (raw && !cleaned && typeof transport.setConnectorName === "function") {
          Promise.resolve(transport.setConnectorName("")).catch(() => {});
        }
        if (cleaned !== state.connectorName) {
          state.connectorName = cleaned;
          state.connectorNameDraft = cleaned || sessionSync.defaultConnectorName;
          domProbe.scanWebConsent();
          renderTop();
          island.renderBottom();
        }
      })
      .catch(() => {});
  } else if (transport.mode !== "extension") {
    try {
      const saved = normalizeConnectorName(localStorage.getItem("axon_web_bridge_connector_name") || "");
      state.connectorName = saved;
      state.connectorNameDraft = saved || sessionSync.defaultConnectorName;
    } catch {}
  }
  if (typeof transport.onConnectorNameChange === "function") {
    unsubConnectorStorage = transport.onConnectorNameChange((/** @type {unknown} */ nextVal) => {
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

  /** @param {KeyboardEvent} event */
  const onKeyDown = (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      const path = event.composedPath?.() ?? [event.target];
      const inOverlay = path.some((n) => n === topHost || n === bottomHost);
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
  /** @param {MouseEvent} event */
  const onPageClick = (event) => {
    const target = /** @type {Node | null} */ (event.target);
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
      if (
        t instanceof Element &&
        (t.hasAttribute("data-gb-bridge-mode-btn") ||
          t.hasAttribute("data-gb-path-reveal") ||
          t.hasAttribute("data-gb-path-toast"))
      ) {
        continue;
      }
      const addedNodes = rec.addedNodes;
      if (addedNodes && addedNodes.length > 0) {
        let allBridgeNodes = true;
        for (let i = 0; i < addedNodes.length; i++) {
          const n = addedNodes[i];
          if (
            !(n instanceof Element) ||
            (!n.hasAttribute("data-gb-path-reveal") && !n.hasAttribute("data-gb-path-toast"))
          ) {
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
          if (
            tag === "REMY-CONFIRMATION-CARD-V2" ||
            tag === "REMY-CONFIRMATION-CARD" ||
            added.hasAttribute?.("data-preview-consent-card") ||
            added.matches?.(CONSENT_CARD_SELECTOR)
          ) {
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
      } catch {}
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
      if (exp) node.textContent = formatRemaining(exp);
    }
  }, 1000);

  if (transport.mode === "extension") {
    const scheduleLivePoll = () => {
      if (destroyed) return;
      const busy =
        !document.hidden &&
        (domProbe.scanDomMcpActivity() ||
          state.dashboard?.activeCalls?.some((/** @type {OverlayActiveCall} */ call) => call && island.isCurrentSessionItem(call)) ||
          island.getLegacyRunningApproval());
      const delay = document.hidden ? 6000 : busy ? 850 : 3000;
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
    } catch {}
    try {
      projectDock?.destroy();
    } catch {}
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
    destroy: destroyOverlay,
  };
}

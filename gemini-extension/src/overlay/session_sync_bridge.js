// @ts-check
/// <reference path="./overlay.d.ts" />
// 会话凭证绑定、连接器状态同步、全量数据轮询、标题自动同步与更新检测桥接

import { getLang, syncLangFromDashboard, t as tr } from "../i18n.js";
import { isHighRiskItem } from "../renderers.js";
import {
  activateGeminiConnector,
  deactivateGeminiConnector,
  extractTicketTokens,
  findComposerEditor,
  formatTicketMarker,
  getEditorPlainText,
  hasConnectorMentionInEditor,
  isNonConnectorMenuText,
  normalizeConnectorName,
  TICKET_MARKER,
} from "./connector_editor.js";
import { findComposerPill } from "./dom_probe.js";
import { compareReleaseVersions, isHomeUrlPath } from "./icons_and_utils.js";
import { ACTIVATED_PATHS_KEY, DEACTIVATED_PATHS_KEY, DISMISSED_UPDATE_KEY, SESSION_MODE_OPTIONS } from "./overlay_bus.js";

/**
 * 创建会话同步、连接器状态与后端刷新控制器。
 * @param {OverlayContext} ctx
 */
export function createSessionSyncBridge(ctx) {
  const { state, transport } = ctx;
  const defaultConnectorName = normalizeConnectorName(transport.defaultConnectorName || "智枢") || "智枢";
  state.connectorNameDraft = defaultConnectorName;

  /** @type {string | null} */
  let homeDraftKey = null;
  /** @type {{ cid: string, token: string, marker: string, path?: string, expires?: number } | null} */
  let pendingHomeTicket = null;
  /** @type {ReturnType<typeof setInterval> | null} */
  let pollTimer = null;
  let lastSilentSig = "";
  const syncedSessionTitles = new Map();

  function effectiveConnectorName() {
    const cleaned = normalizeConnectorName(state.connectorName);
    if (cleaned && !isNonConnectorMenuText(cleaned)) return cleaned;
    return defaultConnectorName;
  }

  /** @param {string} nextName */
  function setConnectorName(nextName) {
    const raw = normalizeConnectorName(nextName);
    const cleaned = isNonConnectorMenuText(raw) ? "" : raw;
    state.connectorName = cleaned;
    state.connectorNameDraft = cleaned || defaultConnectorName;
    if (typeof transport.setConnectorName === "function") {
      Promise.resolve(transport.setConnectorName(cleaned)).catch(() => {});
    } else if (transport.mode !== "extension") {
      try {
        localStorage.setItem("axon_web_bridge_connector_name", cleaned);
      } catch {}
    }
  }

  /** @param {boolean} enabled */
  function setSkipWebConsent(enabled) {
    state.skipWebConsent = Boolean(enabled);
    if (state.skipWebConsent) state.handledFingerprints.clear();
    if (typeof transport.setSkipWebConsent === "function") {
      Promise.resolve(transport.setSkipWebConsent(state.skipWebConsent)).catch(() => {});
    } else if (transport.mode !== "extension") {
      try {
        localStorage.setItem("axon_web_bridge_skip_web_consent_v2", state.skipWebConsent ? "1" : "0");
      } catch {}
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

  /** @param {boolean} [force] */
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
        return Promise.resolve(area.get(DISMISSED_UPDATE_KEY))
          .then((r) => String(r?.[DISMISSED_UPDATE_KEY] ?? "").trim())
          .catch(() => "");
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

  /** @param {string} ver */
  function saveDismissedUpdateVersion(ver) {
    const cleaned = String(ver ?? "").trim();
    state.dismissedUpdateVersion = cleaned;
    if (typeof transport.setDismissedUpdateVersion === "function") {
      Promise.resolve(transport.setDismissedUpdateVersion(cleaned)).catch(() => {});
      return;
    }
    const ext = globalThis.browser ?? globalThis.chrome;
    const area = ext?.storage?.local;
    if (area) {
      try {
        area.set({ [DISMISSED_UPDATE_KEY]: cleaned });
      } catch {}
      return;
    }
    try {
      localStorage.setItem(DISMISSED_UPDATE_KEY, cleaned);
    } catch {}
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
        const hasUpdate =
          typeof info.hasUpdate === "boolean"
            ? info.hasUpdate
            : Boolean(curVer && latestVer && compareReleaseVersions(latestVer, curVer) > 0);
        state.updateInfo = {
          ...info,
          currentVersion: curVer,
          latestVersion: latestVer,
          latestTag: info.latestTag || (latestVer ? `v${latestVer}` : ""),
          hasUpdate,
          repoUrl: info.repoUrl || "",
          releaseUrl: info.releaseUrl || "",
        };
        if (!quiet) {
          if (info.ok === false) {
            ctx.showToast(info.error || tr("overlay.updateCheckFailed"), "error");
          } else if (hasUpdate) {
            if (state.dismissedUpdateVersion === latestVer) {
              saveDismissedUpdateVersion("");
            }
            ctx.showToast(tr("overlay.updateFound", { tag: state.updateInfo.latestTag }), "ok");
          } else {
            ctx.showToast(tr("overlay.updateLatest"), "ok");
          }
        }
      } else if (!quiet) {
        ctx.showToast(tr("overlay.updateUnsupported"), "info");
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

  /** @param {string} pathname */
  function bindSentHomeTicket(pathname) {
    const pending = pendingHomeTicket;
    if (!pending || isHomeUrlPath(pathname)) return;
    if (
      (pending.expires && Date.now() > pending.expires) ||
      !/^\/(?:u\/\d+\/)?app\/[\w-]+$/.test(pathname) ||
      (pending.path && pending.path !== pathname)
    ) {
      pendingHomeTicket = null;
      return;
    }
    pending.path = pathname;
    pending.expires ??= Date.now() + 30000;
    const first = firstUserTurn();
    const firstText = first?.textContent || "";
    if (
      !firstText.includes(pending.marker) &&
      !extractTicketTokens(firstText).some((t) => t.toLowerCase() === pending.token.toLowerCase())
    ) {
      return;
    }
    pendingHomeTicket = null;
    transport
      .chatTicket(pending.cid, pathname, pending.token)
      .then(() => refreshAll(false, true))
      .catch(() => {});
  }

  /**
   * @param {string} pathname
   * @param {string} cid
   * @param {string | null} [fallbackDraftToken]
   * @param {{ headerMode?: boolean }} [options]
   */
  async function fillCurrentChatTicket(pathname, cid, fallbackDraftToken = null, { headerMode = false } = {}) {
    const editor = findComposerEditor(document, ctx.getCachedPill() || null);
    if (!editor || !cid) throw new Error(tr("overlay.errSelectConnAndEditor"));
    let key = pathname;
    /** @type {string | undefined} */
    let draftToken;
    let reply;
    if (isHomeUrlPath(pathname)) {
      homeDraftKey ??= "draft:" + crypto.randomUUID();
      key = homeDraftKey;
      draftToken = extractTicketTokens(getEditorPlainText(editor))[0] || fallbackDraftToken || undefined;
    } else {
      reply = await transport.chatTicket(cid, key, null, true);
      if (location.pathname !== pathname || ctx.isDestroyed()) throw new Error(tr("overlay.errChatSwitched"));
      if (!reply.sessionToken) {
        const firstTurn = firstUserTurn();
        if (!firstTurn) throw new Error(tr("overlay.errWaitHistory"));
        draftToken = extractTicketTokens(firstTurn.textContent || "")[0];
      }
    }
    if (!reply?.sessionToken) reply = await transport.chatTicket(cid, key, draftToken);
    if (
      ctx.isDestroyed() ||
      location.pathname !== pathname ||
      cid !== state.selectedConnectionId ||
      !editor.isConnected ||
      editor !== findComposerEditor(document, ctx.getCachedPill() || null)
    ) {
      throw new Error(tr("overlay.errChatOrEditorSwitched"));
    }
    ctx.fillChatTicketDraft(editor, reply.sessionToken, document, { headerMode });
    if (isHomeUrlPath(pathname)) {
      pendingHomeTicket = { cid, token: reply.sessionToken, marker: formatTicketMarker(reply.sessionToken) };
    }
    ctx.showToast(tr("overlay.toastTokenFilled"), "ok");
    refreshAll(false, true);
  }

  /**
   * @param {string} key
   * @param {Set<string>} targetSet
   * @param {Storage | null} [fallbackStorage]
   */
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
    } catch {}
  }

  loadPathSet(ACTIVATED_PATHS_KEY, state.activatedChatPaths, globalThis.sessionStorage);
  loadPathSet(DEACTIVATED_PATHS_KEY, state.deactivatedChatPaths);
  for (const p of state.deactivatedChatPaths) {
    state.activatedChatPaths.delete(p);
  }

  /**
   * @param {string} key
   * @param {Set<string>} targetSet
   * @param {number} [maxItems]
   */
  function persistPathSet(key, targetSet, maxItems = 100) {
    try {
      const arr = [...targetSet].slice(-maxItems);
      globalThis.localStorage?.setItem(key, JSON.stringify(arr));
    } catch {}
  }

  /** @param {string} pathname */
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

  /** @param {string} pathname */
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

  /**
   * @param {Document} doc
   * @param {string} targetName
   */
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

  /** @param {OverlayDashboard | null | undefined} [dash] */
  function currentChatSession(dash = state.dashboard) {
    const cid = state.selectedConnectionId || dash?.connections?.[0]?.id || "";
    const curPath = location.pathname || "/";
    if (!cid || isHomeUrlPath(curPath)) return null;
    const list = Array.isArray(dash?.chatSessions) ? dash.chatSessions : [];
    return list.find((/** @type {OverlaySession} */ s) => s.cid === cid && s.path === curPath) || null;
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

  /** @param {boolean} [triggerRender] */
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
      targetName,
    });
    state.connectorDraftActive = false;
    state.pendingHomeActivatedAt = 0;
    pendingHomeTicket = null;
    unmarkChatPathActivated(curPath);
    state.connectorPicker = null;
    ctx.showToast(
      res.removedFromEditor ? tr("overlay.toastDeactivatedRemoved", { name: targetName }) : tr("overlay.toastDeactivated", { name: targetName }),
      "info"
    );
    ctx.renderAll();
    return res;
  }

  /** @param {string} [overrideName] */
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
        beforeRestore: shouldFillTicket
          ? async ({ stashedDraft }) => {
              if (ctx.isDestroyed() || location.pathname !== activationPath || state.selectedConnectionId !== activationCid) return;
              const stashedToken = stashedDraft ? extractTicketTokens(stashedDraft)[0] || null : null;
              await fillCurrentChatTicket(activationPath, activationCid, stashedToken, { headerMode: true });
              ticketFilledInHook = true;
            }
          : null,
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
          // fillCurrentChatTicket 已提示
        } else if (res.status === "already_active") {
          ctx.showToast(tr("overlay.toastAlreadyAttached", { name: res.name }), "ok");
        } else if (res.autoDetected) {
          ctx.showToast(tr("overlay.toastAutoDetected", { name: res.name }), "ok");
        } else {
          ctx.showToast(tr("overlay.toastActivated", { name: res.name }), "ok");
        }
      } else if (res.status === "needs_choice") {
        state.connectorPicker = {
          candidates: res.candidates || [],
          draft: effectiveConnectorName(),
          error: "",
        };
        ctx.showToast(tr("overlay.toastMultipleConns"), "info");
      } else if (res.status === "no_editor") {
        ctx.showToast(tr("overlay.toastNoEditor"), "error");
      } else if (res.status === "menu_timeout") {
        ctx.showToast(tr("overlay.toastNoMentionMenu"), "error");
      } else {
        state.connectorPicker = {
          candidates: [],
          draft: effectiveConnectorName(),
          error: tr("overlay.errConnNotInMenu", { name: targetName }),
        };
      }
      return res;
    } catch (caught) {
      const err = /** @type {Error & { message?: string }} */ (caught);
      if (!ctx.isDestroyed()) ctx.showToast(err?.message || tr("overlay.toastActivateFailed"), "error");
      return { status: "error", message: err?.message || "" };
    } finally {
      if (ctx.isDestroyed()) return;
      state.activatingConnector = false;
      ctx.renderAll();
    }
  }

  function detectGeminiSessionTitle() {
    const fromDoc = String(document.title ?? "")
      .replace(/\s*[-–|]\s*Google Gemini$/i, "")
      .replace(/\s*[-–|]\s*Gemini$/i, "")
      .trim();
    let candidate = fromDoc;
    if (!candidate || /^(google\s+)?gemini$/i.test(candidate)) {
      try {
        const active = document.querySelector(
          'a[aria-current="page"], [class*="conversation"][class*="selected"], [data-test-id="conversation"].selected'
        );
        if (active) {
          const titleNode =
            typeof active.querySelector === "function"
              ? active.querySelector('.conversation-title, [class*="title"]')
              : null;
          let raw = "";
          if (titleNode) {
            raw = String(titleNode.textContent || "");
          } else if (typeof active.cloneNode === "function") {
            const clone = /** @type {Element} */ (active.cloneNode(true));
            if (typeof clone.querySelectorAll === "function") {
              clone
                .querySelectorAll(
                  'mat-icon, svg, button, [aria-hidden="true"], .google-symbols, .material-icons, .material-symbols-outlined'
                )
                .forEach((node) => node.remove?.());
            }
            raw = String(clone.textContent || "");
          } else {
            raw = String(active.textContent || "");
          }
          candidate = raw.replace(/\s+/g, " ").trim();
        }
      } catch {
        candidate = "";
      }
    }
    if (!candidate || /^(google\s+)?gemini$|^新对话$|^开启对话$|^new chat$/i.test(candidate)) {
      return "";
    }
    return candidate.length > 32 ? candidate.slice(0, 32).trim() : candidate;
  }

  /** @param {OverlayDashboard | null | undefined} [dash] */
  function maybeAutoSyncSessionTitle(dash = state.dashboard) {
    if (typeof transport.setSessionName !== "function") return;
    const curSess = currentChatSession(dash);
    if (!curSess?.number) return;
    const title = detectGeminiSessionTitle();
    if (!title) return;
    const prev = syncedSessionTitles.get(curSess.number);
    const shouldSync = !curSess.name || (prev && curSess.name === prev && prev !== title);
    if (!shouldSync || prev === title) return;
    syncedSessionTitles.set(curSess.number, title);
    Promise.resolve(transport.setSessionName(curSess.number, title)).catch(() => {
      if (syncedSessionTitles.get(curSess.number) === title) {
        if (prev === undefined) syncedSessionTitles.delete(curSess.number);
        else syncedSessionTitles.set(curSess.number, prev);
      }
    });
  }

  /** @param {string} mode */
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
      const label = modeOpt ? tr(modeOpt.labelKey) : mode;
      ctx.showToast(tr("overlay.toastSessionModeSet", { label }), "ok");
      await refreshAll(false, true);
    } catch (caught) {
      const error = /** @type {Error & { message?: string }} */ (caught);
      ctx.showToast(error?.message || tr("overlay.errSessionModeFailed"), "error");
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

  /**
   * @param {boolean} [resetDraft]
   * @param {boolean} [silent]
   */
  async function refreshAll(resetDraft = false, silent = false) {
    if (state.loading && silent) return;
    state.loading = true;
    try {
      const dash = await transport.getDashboard();
      state.dashboard = dash;
      if (dash?.uiLanguage) syncLangFromDashboard(dash.uiLanguage);
      state.transportError = null;

      const hasDashSummary =
        Object.prototype.hasOwnProperty.call(dash ?? {}, "lastToolCall") ||
        Array.isArray(dash?.activeCalls);
      const needApprovals =
        !silent ||
        (dash?.pendingCount ?? 0) > 0 ||
        state.approvals.some((/** @type {OverlayApproval} */ a) => a.status === "pending" || a.status === "running");
      const needActivity = !silent || state.drawerTab === "records" || !hasDashSummary;

      const [appRes, actRes] = await Promise.all([
        needApprovals && typeof transport.listApprovals === "function"
          ? transport.listApprovals().catch(() => ({ items: [] }))
          : Promise.resolve(null),
        needActivity && typeof transport.listActivity === "function"
          ? transport.listActivity(null).catch(() => ({ items: [], nextCursor: null }))
          : Promise.resolve(null),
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
            if (!Number.isFinite(ageMs) || ageMs < 20000) {
              const callRisk =
                lt.status === "denied" || lt.status === "failed" || isHighRiskItem(lt)
                  ? "high"
                  : "normal";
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
            if (!Number.isFinite(ageMs) || ageMs < 20000) {
              const callRisk =
                newestFresh.status === "denied" || newestFresh.status === "failed" || isHighRiskItem(newestFresh)
                  ? "high"
                  : "normal";
              ctx.triggerRecentMcpGlow(newestFresh.action, callRisk, 5600, newestFresh.summary || "", newestFresh.sessionPath);
            }
          }
        }
        if (silent && state.activities.length > freshActs.length && state.drawerTab === "records") {
          const seen = new Set(freshActs.map((/** @type {OverlayActivity} */ x) => x.id));
          state.activities = [...freshActs, ...state.activities.filter((/** @type {OverlayActivity} */ x) => !seen.has(x.id))];
        } else {
          state.activities = freshActs;
          state.activityNextCursor = actRes.nextCursor ?? null;
        }
      }
      if (ctx.isDestroyed()) return;
      ctx.syncPolicySelection(resetDraft);
      maybeAutoSyncSessionTitle(state.dashboard);
      ensureRunningPoll();
    } catch (caught) {
      const error = /** @type {Error & { message?: string }} */ (caught);
      if (ctx.isDestroyed()) return;
      state.transportError = error?.message || tr("overlay.errNotConnected");
      state.dashboard = null;
      state.approvals = [];
      state.activities = [];
      state.activityNextCursor = null;
    } finally {
      state.loading = false;
      if (!ctx.isDestroyed()) {
        const nextSig = JSON.stringify({
          path: location.pathname || "/",
          lang: getLang(),
          err: state.transportError,
          st: state.dashboard?.service?.state,
          enf: state.dashboard?.enforcement,
          proj: state.selectedProjectId,
          projs: (state.dashboard?.projects ?? []).map((/** @type {OverlayProject} */ p) => `${p.id}:${p.isDefault ? 1 : 0}`),
          wsAdd: Boolean(state.dashboard?.capabilities?.workspaceAdd),
          pathReveal: Boolean(state.dashboard?.capabilities?.pathReveal),
          rev: state.policyRevision,
          conns: state.dashboard?.connections?.length ?? 0,
          activeCalls: (state.dashboard?.activeCalls ?? []).map((/** @type {OverlayActiveCall} */ c) => [c?.id || c?.action || c?.tool, c?.sessionPath]),
          lastTool: state.dashboard?.lastToolCall
            ? [state.dashboard.lastToolCall.id, state.dashboard.lastToolCall.status, state.dashboard.lastToolCall.sessionPath]
            : null,
          apps: state.approvals.map((/** @type {OverlayApproval} */ a) => `${a.id}:${a.status}`),
          notes: (state.dashboard?.ownerNotes ?? []).map((/** @type {OverlayOwnerNote} */ n) => [n.id, n.status, n.from]),
          acts: state.activities.slice(0, 8).map((/** @type {OverlayApproval} */ a) => `${a.id}:${a.status}`),
        });
        if (!silent || nextSig !== lastSilentSig) {
          lastSilentSig = nextSig;
          if (silent && state.workspaceAddForm) {
            ctx.renderBottom();
          } else if (
            silent &&
            ctx.isTypingInNoteInput() &&
            ctx.activeApprovals().length === 0 &&
            state.detectedConsentCards.length === 0
          ) {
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
    cleanupTimers,
  };
}

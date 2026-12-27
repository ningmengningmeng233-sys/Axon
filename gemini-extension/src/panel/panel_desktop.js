// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 侧栏桌面端快捷控制条子模块

import {
  IS_DESKTOP,
  approveLink,
  copyDesktopText,
  openSkillFolder,
  pickFolderAndAdd,
  restartDesktopService,
  rotateSecretUrl,
  setAlwaysOnTop,
  startDesktopService,
  stopCall,
  stopDesktopService,
} from "../client.js";
import { t } from "../i18n.js";
import { $ } from "./panel_helpers.js";

export function createDesktopBarController({ state, showToast, refreshAll, setActiveTab }) {
  function syncDesktopFormFromInfo(info, force = false) {
    if (!info?.prefs) return;
    if (state.desktopFormInitialized && state.desktopFormDirty && !force) return;
    state.desktopForm = {
      mode: info.prefs.mode === "serve" ? "serve" : "tunnel",
      authMode: info.prefs.authMode === "secret-url" ? "secret-url" : "oauth",
      origin: info.prefs.origin || "",
      tunnelToken: info.prefs.tunnelToken || "",
      port: info.prefs.port ? String(info.prefs.port) : "",
    };
    state.desktopFormInitialized = true;
    state.desktopFormDirty = false;
    const originEl = $("desktop-origin-input");
    const tokenEl = $("desktop-token-input");
    const portEl = $("desktop-port-input");
    if (originEl && document.activeElement !== originEl) originEl.value = state.desktopForm.origin;
    if (tokenEl && document.activeElement !== tokenEl) tokenEl.value = state.desktopForm.tunnelToken;
    if (portEl && document.activeElement !== portEl) portEl.value = state.desktopForm.port;
  }

  function readDesktopFormConfig() {
    const origin = ($("desktop-origin-input")?.value ?? state.desktopForm.origin ?? "").trim();
    const tunnelToken = ($("desktop-token-input")?.value ?? state.desktopForm.tunnelToken ?? "").trim();
    const portText = ($("desktop-port-input")?.value ?? state.desktopForm.port ?? "").trim();
    const portNum = portText ? Number.parseInt(portText, 10) : null;
    return {
      mode: state.desktopForm.mode,
      authMode: state.desktopForm.authMode,
      origin,
      tunnelToken,
      port: Number.isFinite(portNum) ? portNum : null,
    };
  }

  function renderDesktopBar() {
    const bar = $("desktop-bar");
    const pinBtn = $("pin-toggle");
    if (!bar) return;
    if (!IS_DESKTOP) {
      bar.hidden = true;
      if (pinBtn) pinBtn.hidden = true;
      return;
    }
    bar.hidden = false;
    if (pinBtn) {
      pinBtn.hidden = false;
      pinBtn.setAttribute("aria-pressed", String(Boolean(state.alwaysOnTop)));
      pinBtn.title = state.alwaysOnTop ? t("desktop.pinOnTitle") : t("desktop.pinOffTitle");
    }
    const info = state.desktopInfo;
    const controlsEl = $("desktop-service-controls");
    const lifecycleEl = $("desktop-lifecycle-badge");
    const startBtn = $("desktop-service-start");
    const stopSvcBtn = $("desktop-service-stop");
    const compatCheck = $("desktop-compat-auth");
    const rotateBtn = $("desktop-rotate-secret");
    const compatNote = $("desktop-compat-note");
    const modeTunnelBtn = $("desktop-mode-tunnel");
    const modeServeBtn = $("desktop-mode-serve");
    const endpointEl = $("desktop-endpoint");
    const copyBtn = $("desktop-copy-endpoint");
    const pairForm = $("desktop-pair-form");
    const hintEl = $("desktop-pair-hint");
    const stopBtn = $("desktop-stop-call");
    const skillBtn = $("desktop-open-skill");
    const bodyEl = $("desktop-bar-body");
    const toggleBtn = $("desktop-bar-toggle");
    const toggleLabelEl = $("desktop-bar-toggle-label");
    const summaryEl = $("desktop-collapse-summary");
    const pendingBadgeEl = $("desktop-collapse-pending");
    const quickCopyBtn = $("desktop-quick-copy");

    const lifecycle = info?.lifecycle || (state.dashboard?.service?.state === "ready" ? "running" : "stopped");
    const activeAuth = info?.authMode || state.desktopForm.authMode || "oauth";
    const isRunningOrStarting = lifecycle === "running" || lifecycle === "starting";
    const isCompatSelected = info?.canControlService
      ? state.desktopForm.authMode === "secret-url"
      : activeAuth === "secret-url";

    const collapsed = Boolean(state.desktopBarCollapsed);
    bar.dataset.collapsed = String(collapsed);
    if (bodyEl) {
      bodyEl.hidden = collapsed;
    }
    if (toggleBtn) {
      toggleBtn.setAttribute("aria-expanded", String(!collapsed));
      toggleBtn.title = collapsed ? t("desktop.collapseTitleExpand") : t("desktop.collapseTitle");
    }
    if (toggleLabelEl) {
      toggleLabelEl.textContent = collapsed ? t("desktop.expand") : t("desktop.collapse");
    }

    if (controlsEl) {
      controlsEl.hidden = !info?.canControlService;
    }
    if (modeTunnelBtn && modeServeBtn) {
      modeTunnelBtn.setAttribute("aria-checked", String(state.desktopForm.mode === "tunnel"));
      modeServeBtn.setAttribute("aria-checked", String(state.desktopForm.mode === "serve"));
    }
    if (compatCheck) {
      compatCheck.checked = state.desktopForm.authMode === "secret-url";
    }
    if (rotateBtn) {
      rotateBtn.hidden = !isCompatSelected && activeAuth !== "secret-url";
      rotateBtn.disabled = state.desktopServiceBusy;
    }
    if (compatNote) {
      compatNote.hidden = !isCompatSelected;
      if (isCompatSelected) {
        compatNote.textContent =
          isRunningOrStarting && activeAuth !== "secret-url"
            ? t("desktop.compatPendingRestart")
            : t("desktop.compatNote");
      }
    }
    const modeTag = info?.mode ? " · " + info.mode : "";
    const lifecycleKey = `desktop.lifecycle.${lifecycle}`;
    const lifecycleLabel = t(lifecycleKey) !== lifecycleKey ? t(lifecycleKey) : lifecycle;
    const lifecycleText = lifecycleLabel + (isRunningOrStarting ? modeTag : "");
    if (lifecycleEl) {
      lifecycleEl.dataset.state = lifecycle;
      lifecycleEl.textContent = lifecycleText;
    }
    if (summaryEl) {
      summaryEl.dataset.state = lifecycle;
      summaryEl.textContent = lifecycleText;
    }
    if (startBtn && stopSvcBtn) {
      startBtn.disabled = state.desktopServiceBusy || lifecycle === "starting" || lifecycle === "stopping";
      stopSvcBtn.disabled = state.desktopServiceBusy || lifecycle === "stopping";
      if (lifecycle === "running") {
        startBtn.textContent = state.desktopFormDirty ? t("desktop.applyAndRestart") : t("desktop.restart");
        stopSvcBtn.hidden = false;
      } else if (lifecycle === "starting") {
        startBtn.textContent = t("desktop.starting");
        stopSvcBtn.hidden = false;
      } else {
        startBtn.textContent = t("desktop.startMode", { mode: state.desktopForm.mode });
        stopSvcBtn.hidden = true;
      }
    }

    const endpoint =
      info?.mcpEndpoint ||
      (state.dashboard?.service?.origin ? state.dashboard.service.origin + (info?.mcpPath || "/mcp") : "");
    if (endpointEl && copyBtn) {
      if (endpoint && lifecycle === "running") {
        endpointEl.textContent = endpoint;
        endpointEl.title = endpoint;
        copyBtn.disabled = false;
      } else if (info?.startupError && lifecycle === "error") {
        endpointEl.textContent = t("desktop.startFailedPrefix", { error: info.startupError });
        endpointEl.title = info.startupError;
        copyBtn.disabled = true;
      } else if (lifecycle === "starting") {
        endpointEl.textContent =
          state.desktopForm.mode === "tunnel" ? t("desktop.startingTunnel") : t("desktop.startingLocal");
        endpointEl.title = "";
        copyBtn.disabled = true;
      } else if (endpoint) {
        endpointEl.textContent = endpoint;
        endpointEl.title = endpoint;
        copyBtn.disabled = false;
      } else {
        endpointEl.textContent = t("desktop.stoppedSelectMode");
        endpointEl.title = "";
        copyBtn.disabled = true;
      }
    }
    const hasValidEndpoint = Boolean(
      endpoint && endpoint.startsWith("http") && lifecycle !== "starting" && lifecycle !== "error"
    );
    if (quickCopyBtn) {
      quickCopyBtn.hidden = !collapsed || !hasValidEndpoint;
    }
    if (pairForm) {
      pairForm.hidden = isCompatSelected;
    }
    const pendingLinks = !isCompatSelected && activeAuth === "oauth" ? Number(info?.pendingLinks ?? 0) : 0;
    if (pendingBadgeEl) {
      pendingBadgeEl.hidden = pendingLinks <= 0;
      pendingBadgeEl.textContent = t("desktop.pendingPairBadge", { count: pendingLinks });
    }
    if (hintEl) {
      if (pendingLinks > 0) {
        hintEl.hidden = false;
        hintEl.textContent = t("desktop.pendingPairHint", { count: pendingLinks });
      } else {
        hintEl.hidden = true;
        hintEl.textContent = "";
      }
    }
    if (skillBtn) {
      skillBtn.hidden = !info?.skillDir;
    }
    if (stopBtn) {
      const activeCalls = state.dashboard?.activeCalls ?? [];
      const runningCall = activeCalls.find((c) => c?.id);
      if (runningCall) {
        stopBtn.hidden = false;
        stopBtn.dataset.callId = runningCall.id;
        stopBtn.textContent = t("desktop.stopCallCount", { count: activeCalls.length });
      } else {
        stopBtn.hidden = true;
        delete stopBtn.dataset.callId;
      }
    }
  }

  function setupDesktopControls() {
    if (!IS_DESKTOP) return;
    try {
      state.desktopBarCollapsed = localStorage.getItem("axon_web_bridge_desktop_bar_collapsed") === "1";
    } catch {}

    const toggleDesktopBar = () => {
      state.desktopBarCollapsed = !state.desktopBarCollapsed;
      try {
        localStorage.setItem("axon_web_bridge_desktop_bar_collapsed", state.desktopBarCollapsed ? "1" : "0");
      } catch {}
      renderDesktopBar();
    };
    $("desktop-bar-toggle")?.addEventListener("click", toggleDesktopBar);
    $("desktop-bar-toggle-label")?.addEventListener("click", toggleDesktopBar);

    let pinBusy = false;
    $("pin-toggle")?.addEventListener("click", async () => {
      if (pinBusy) return;
      pinBusy = true;
      const next = !state.alwaysOnTop;
      try {
        const res = await setAlwaysOnTop(next);
        if (res?.ok !== false) {
          state.alwaysOnTop = Boolean(res?.alwaysOnTop ?? next);
          renderDesktopBar();
          showToast(state.alwaysOnTop ? t("desktop.pinEnabled") : t("desktop.pinDisabled"));
        } else {
          state.alwaysOnTop = Boolean(res?.alwaysOnTop ?? state.alwaysOnTop);
          renderDesktopBar();
          showToast(res?.error || t("desktop.pinFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.pinFailed"), "error");
      } finally {
        pinBusy = false;
      }
    });

    const selectMode = (mode) => {
      state.desktopForm.mode = mode;
      state.desktopFormDirty = true;
      renderDesktopBar();
    };
    $("desktop-mode-tunnel")?.addEventListener("click", () => selectMode("tunnel"));
    $("desktop-mode-serve")?.addEventListener("click", () => selectMode("serve"));

    $("desktop-compat-auth")?.addEventListener("change", (event) => {
      state.desktopForm.authMode = event.target.checked ? "secret-url" : "oauth";
      state.desktopFormDirty = true;
      renderDesktopBar();
    });

    for (const inputId of ["desktop-origin-input", "desktop-token-input", "desktop-port-input"]) {
      $(inputId)?.addEventListener("input", () => {
        state.desktopFormDirty = true;
        renderDesktopBar();
      });
    }

    $("desktop-service-start")?.addEventListener("click", async () => {
      if (state.desktopServiceBusy) return;
      const portText = ($("desktop-port-input")?.value ?? "").trim();
      if (portText) {
        const parsedPort = Number.parseInt(portText, 10);
        if (!Number.isFinite(parsedPort) || parsedPort < 1024 || parsedPort > 65535) {
          showToast(t("desktop.portRangeError"), "error");
          return;
        }
      }
      state.desktopServiceBusy = true;
      renderDesktopBar();
      try {
        const cfg = readDesktopFormConfig();
        const isRunning = state.desktopInfo?.lifecycle === "running" || state.desktopInfo?.lifecycle === "starting";
        const res = isRunning ? await restartDesktopService(cfg) : await startDesktopService(cfg);
        if (res?.ok) {
          state.desktopFormDirty = false;
          showToast(isRunning ? t("desktop.restartingService") : t("desktop.startingServiceMode", { mode: cfg.mode }));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.startServiceFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.startServiceFailed"), "error");
      } finally {
        state.desktopServiceBusy = false;
        renderDesktopBar();
      }
    });

    $("desktop-service-stop")?.addEventListener("click", async () => {
      if (state.desktopServiceBusy) return;
      state.desktopServiceBusy = true;
      renderDesktopBar();
      try {
        const res = await stopDesktopService();
        if (res?.ok) {
          showToast(t("desktop.serviceStopped"));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.stopServiceFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.stopServiceFailed"), "error");
      } finally {
        state.desktopServiceBusy = false;
        renderDesktopBar();
      }
    });

    $("desktop-rotate-secret")?.addEventListener("click", async () => {
      if (state.desktopServiceBusy) return;
      if (typeof globalThis.confirm === "function" && !globalThis.confirm(t("desktop.rotateConfirm"))) {
        return;
      }
      state.desktopServiceBusy = true;
      renderDesktopBar();
      try {
        const res = await rotateSecretUrl();
        if (res?.ok) {
          showToast(res.message || t("desktop.rotateDone"));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.rotateFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.rotateFailed"), "error");
      } finally {
        state.desktopServiceBusy = false;
        renderDesktopBar();
      }
    });

    const copyEndpointUrl = async () => {
      const endpoint = $("desktop-endpoint")?.textContent?.trim();
      if (!endpoint || !endpoint.startsWith("http")) return;
      const res = await copyDesktopText(endpoint);
      if (res?.ok) {
        showToast(t("desktop.copiedUrlGuide"));
      } else {
        try {
          await navigator.clipboard.writeText(endpoint);
          showToast(t("desktop.copiedUrl"));
        } catch {
          showToast(t("desktop.copyFailed"), "error");
        }
      }
    };
    $("desktop-copy-endpoint")?.addEventListener("click", copyEndpointUrl);
    $("desktop-quick-copy")?.addEventListener("click", (event) => {
      event.stopPropagation();
      copyEndpointUrl();
    });

    $("desktop-pair-form")?.addEventListener("submit", async (event) => {
      event.preventDefault();
      const input = $("desktop-pair-input");
      const raw = input?.value?.trim() ?? "";
      if (!raw) {
        showToast(t("desktop.pairEmpty"), "error");
        return;
      }
      const btn = $("desktop-pair-submit");
      if (btn) btn.disabled = true;
      try {
        const res = await approveLink(raw);
        if (res?.ok) {
          if (input) input.value = "";
          showToast(res.message || t("desktop.pairApproved"));
          await refreshAll(true);
        } else {
          showToast(res?.error || t("desktop.pairInvalid"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.pairFailed"), "error");
      } finally {
        if (btn) btn.disabled = false;
      }
    });

    $("desktop-add-folder")?.addEventListener("click", async () => {
      const btn = $("desktop-add-folder");
      if (btn) btn.disabled = true;
      try {
        const res = await pickFolderAndAdd();
        if (res?.cancelled) return;
        if (res?.ok) {
          showToast(t("desktop.folderAdded", { target: res.projectId || res.path }));
          await refreshAll(true);
          setActiveTab("permissions");
        } else {
          showToast(res?.error || t("desktop.folderAddFailed"), "error");
        }
      } catch (err) {
        showToast(err?.message || t("desktop.folderAddFailed"), "error");
      } finally {
        if (btn) btn.disabled = false;
      }
    });

    $("desktop-open-skill")?.addEventListener("click", async () => {
      const res = await openSkillFolder();
      if (!res?.ok) {
        showToast(res?.error || t("desktop.openSkillFailed"), "error");
      }
    });

    $("desktop-stop-call")?.addEventListener("click", async () => {
      const callId = $("desktop-stop-call")?.dataset?.callId;
      if (!callId) return;
      try {
        await stopCall(callId);
        showToast(t("desktop.stopCallSent"));
        await refreshAll(false);
      } catch (err) {
        showToast(err?.message || t("desktop.stopCallFailed"), "error");
      }
    });

    globalThis.__axonDesktopFocusApprovals = () => {
      state.approvalFilter = "pending";
      setActiveTab("approvals");
      refreshAll(false, true);
    };

    globalThis.__axonDesktopSyncPin = (pinned) => {
      state.alwaysOnTop = Boolean(pinned);
      renderDesktopBar();
    };
  }

  return {
    syncDesktopFormFromInfo,
    readDesktopFormConfig,
    renderDesktopBar,
    setupDesktopControls,
  };
}

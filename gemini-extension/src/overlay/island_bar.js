// @ts-check
/// <reference path="./overlay.d.ts" />
// 灵动岛状态条与底栏主视图控制器：流光信号判定、紧凑/展开切换与底栏交互渲染

import { t as tr } from "../i18n.js";
import { describePolicySummary, el, isHighRiskItem } from "../renderers.js";
import { formatLiveCallLabel, isHomeUrlPath, svgIcon } from "./icons_and_utils.js";
import { createIslandAnchorController } from "./island_anchor.js";
import { RECENT_CALL_FADE_MS, SESSION_MODE_BADGE_KEYS } from "./overlay_bus.js";

/**
 * 创建灵动岛与底栏控制器。
 * @param {OverlayContext} ctx
 */
export function createIslandBarController(ctx) {
  const { state, transport, bottomRoot, particleLayer } = ctx;

  /** @type {ReturnType<typeof setTimeout> | null} */
  let recentCallTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let recentCallFadeTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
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
    clearGlowFadeTimer,
  });

  function applyIslandCompactInPlace(compact) {
    const curBar = bottomRoot.querySelector(".gb-bar");
    const extraEl = curBar?.querySelector(".gb-island-extra");
    if (!curBar || !extraEl || curBar.getAttribute("data-island") !== "true") return false;
    curBar.setAttribute("data-island-compact", String(compact));
    curBar.setAttribute("aria-expanded", String(!compact));
    curBar.setAttribute("aria-label", compact ? tr("overlay.barAriaCompact") : tr("overlay.barAria"));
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
    // 每次打开设置卡片一律默认显示摘要！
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
    // 新版以 activeCalls 为准；全局审批队列可能没有会话路径。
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
      until,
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
    // 1) 后端若直接上报正在进行中的调用列表（向前兼容）
    const activeCalls = Array.isArray(dash?.activeCalls)
      ? dash.activeCalls.filter((call) => call && isCurrentSessionItem(call))
      : [];
    if (activeCalls.length > 0) {
      const stoppable = activeCalls.find((call) => call.stoppable && call.id);
      const first = stoppable || activeCalls[0];
      const act = first?.action || first?.tool || "";
      return {
        active: true,
        mode: "running",
        risk: isHighRiskItem({ action: act, risk: first?.risk }) ? "high" : "normal",
        label: formatLiveCallLabel(act, first?.summary || first?.command || ""),
        stopCallId: stoppable ? stoppable.id : null,
      };
    }

    // 2) 本机审批队列中正在执行
    const runningApp = getLegacyRunningApproval();
    if (runningApp) {
      const appDetail =
        runningApp.command ||
        (Array.isArray(runningApp.targets) && runningApp.targets[0] ? String(runningApp.targets[0]) : "");
      return {
        active: true,
        mode: "running",
        risk: isHighRiskItem(runningApp) ? "high" : "normal",
        label: formatLiveCallLabel(runningApp.action, appDetail),
      };
    }

    // 3) 网页 DOM 检测到当前回答正在调我方 MCP 工具
    if (state.domMcpCalling) {
      return {
        active: true,
        mode: "running",
        risk: "normal",
        label: tr("overlay.mcpCalling"),
      };
    }

    // 4) 待确认的本机审批或网页确认卡（与上方确认卡片同步转速和相位）
    const pendingApp = state.approvals.find((a) => a.status === "pending");
    if (pendingApp) {
      return {
        active: true,
        mode: "pending",
        risk: isHighRiskItem(pendingApp) ? "high" : "normal",
        label: null,
      };
    }
    if (state.detectedConsentCards.length > 0) {
      const hasRisky = state.detectedConsentCards.some((c) => c.risky);
      return {
        active: true,
        mode: "pending",
        risk: hasRisky ? "high" : "normal",
        label: null,
      };
    }

    // 5) 自动放行的近期 MCP 调用余韵脉冲（保持数秒后平滑渐隐消失）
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
        fadeElapsedMs,
      };
    }
    const latestAct = state.activities[0];
    if (!Array.isArray(dash?.activeCalls) && latestAct?.status === "running" && isCurrentSessionItem(latestAct)) {
      const ageMs = latestAct.createdAt ? Date.now() - Date.parse(latestAct.createdAt) : 0;
      if (!Number.isFinite(ageMs) || ageMs < 5 * 60 * 1000) {
        return {
          active: true,
          mode: "running",
          risk: isHighRiskItem(latestAct) ? "high" : "normal",
          label: formatLiveCallLabel(latestAct.action, latestAct.summary),
        };
      }
    }

    // 6) 当前会话或输入框处于「已激活」状态：外圈流光持续轻柔流转（未激活则不转；真正调用工具时上方分支自动加速）
    if (ctx.isConnectorActiveNow()) {
      return {
        active: true,
        mode: "pending",
        risk: "normal",
        label: null,
        passiveGlow: true,
      };
    }

    return { active: false, mode: "idle", risk: "normal", label: null };
  }

  function renderBottom(skipSync = false) {
    const dash = state.dashboard;
    const svcState = state.transportError
      ? "error"
      : !dash
        ? "loading"
        : dash.service?.state === "ready"
          ? "ready"
          : "offline";

    const active = ctx.activeApprovals();
    const mcpSignal = getActiveMcpSignal();
    const hasPoppedCard = Boolean(
      state.drawerTab ||
        state.connectorPicker ||
        (active.length > 0 && !state.cardMinimized) ||
        (state.detectedConsentCards.length > 0 && !state.webCardMinimized)
    );
    const dotState =
      svcState === "ready" && mcpSignal.active
        ? mcpSignal.risk === "high"
          ? "calling-high"
          : hasPoppedCard
            ? "calling-paused"
            : "calling"
        : svcState;

    const islandMode = !anchor.isExplicitComposer() && anchor.getLastIsHomeMode();
    const visualIsland = anchor.getShuttleState().active && anchor.getShuttleState().holdFrames > 0 ? !anchor.getShuttleState().targetIsHome : islandMode;
    const hasUrgentIslandActivity = Boolean(
      (mcpSignal.active && !mcpSignal.passiveGlow) ||
        active.length > 0 ||
        state.detectedConsentCards.length > 0 ||
        state.drawerTab ||
        state.connectorPicker
    );
    const isShuttleReturning = Boolean(
      anchor.getShuttleState().active &&
        anchor.getShuttleState().targetIsHome &&
        anchor.getShuttleState().holdFrames === 0 &&
        !anchor.getShuttleState().compactSwitched &&
        !state.islandExpanded &&
        !hasUrgentIslandActivity
    );
    const islandCompact = Boolean(
      visualIsland && !isShuttleReturning && !state.islandExpanded && !hasUrgentIslandActivity
    );
    const dotAbsorbing = Boolean(state.dotAbsorbUntil && performance.now() < state.dotAbsorbUntil);
    const statusDotEl = el("span", {
      class: "gb-dot",
      "data-s": dotState,
      "data-absorb": dotAbsorbing ? "true" : null,
    });
    const statusTextEl =
      svcState === "offline"
        ? el("span", { style: "color:var(--warn);font-weight:450;", text: tr("overlay.barOffline") })
        : svcState === "error"
          ? el("span", { style: "color:var(--danger);font-weight:450;", text: tr("overlay.barDisconnected") })
          : null;

    const midExtras = [];
    if (mcpSignal.active && mcpSignal.label) {
      const livePill = el(
        "span",
        {
          class: "gb-bar-live",
          "data-action": "open-records-live",
          "data-risk": mcpSignal.risk,
          "data-fading": mcpSignal.fading ? "true" : null,
          title: mcpSignal.fading
            ? tr("overlay.barDoneHint", { label: mcpSignal.label })
            : tr("overlay.barCallingHint", { label: mcpSignal.label }),
        },
        [el("span", { class: "gb-bar-live-text", text: mcpSignal.label })]
      );
      if (mcpSignal.fading && Number.isFinite(mcpSignal.fadeElapsedMs)) {
        livePill.style.animationDelay = `-${(mcpSignal.fadeElapsedMs / 1000).toFixed(3)}s`;
      }
      if (mcpSignal.stopCallId && typeof transport.stopCall === "function") {
        const stopping = state.stoppingCallIds.has(mcpSignal.stopCallId);
        const stopBtn = el(
          "button",
          {
            type: "button",
            class: "gb-stop-pill",
            disabled: stopping,
            "data-call-id": mcpSignal.stopCallId,
            title: stopping ? tr("overlay.barStoppingCmd") : tr("overlay.barStopCmd"),
            "aria-label": stopping ? tr("overlay.barStoppingShort") : tr("overlay.barStopCmd"),
          },
          stopping
            ? [el("span", { text: "…" })]
            : [el("span", { class: "gb-stop-sq", "aria-hidden": "true" })]
        );
        stopBtn.addEventListener("click", (event) => {
          if (!ctx.isTrustedClick(event)) return;
          ctx.submitStopCall(mcpSignal.stopCallId);
        });
        midExtras.push(
          el("span", { class: "gb-bar-live-group", "data-risk": mcpSignal.risk }, [livePill, stopBtn])
        );
      } else {
        midExtras.push(livePill);
      }
    }

    const needsPair =
      svcState === "ready" &&
      dash?.enforcement === "active" &&
      (dash?.connections?.length ?? 0) === 0;

    if (svcState === "error" || svcState === "offline" || needsPair) {
      const guideBtn = el(
        "button",
        {
          type: "button",
          class: "gb-bar-btn",
          "data-tone": "cobalt",
          "data-active": String(state.drawerTab === "setup"),
        },
        [svgIcon("terminal", 12), el("span", { text: needsPair ? tr("overlay.barPairGemini") : tr("overlay.barConnectLocal") })]
      );
      guideBtn.addEventListener("click", () => openOrToggleDrawer("setup"));
      midExtras.push(el("span", { class: "gb-bar-sep", "aria-hidden": "true" }), guideBtn);
    }

    if (active.length > 0) {
      const pendingBtn = el("button", {
        type: "button",
        class: "gb-bar-btn",
        "data-tone": "cobalt",
        text: tr("overlay.barPendingCount", { count: active.length }),
      });
      pendingBtn.addEventListener("click", () => {
        state.cardMinimized = !state.cardMinimized;
        ctx.renderAll();
      });
      midExtras.push(pendingBtn);
    }

    if (state.detectedConsentCards.length > 0) {
      const count = state.detectedConsentCards.length;
      const consentChip = el("button", {
        type: "button",
        class: "gb-bar-btn",
        "data-tone": "warn",
        text: count > 1 ? tr("overlay.barWebConsentCount", { count }) : tr("overlay.webConsentBadge"),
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

    const right = el("div", { class: "gb-bar-right" });
    if (svcState === "ready" && !needsPair) {
      const isActivated = ctx.isConnectorActiveNow();
      const targetConnName = ctx.effectiveConnectorName();
      const compactActivated = isActivated && !state.activatingConnector;
      const morphElapsed = state.activateMorph
        ? Math.max(0, performance.now() - state.activateMorph.startedAt)
        : Infinity;
      const isMorphing = Boolean(compactActivated && state.activateMorph && morphElapsed < state.activateMorph.durationMs);
      let activateContent;
      if (isMorphing) {
        const delayStr = `-${(morphElapsed / 1000).toFixed(3)}s`;
        const plugWrap = el("span", { class: "gb-act-plug", "aria-hidden": "true" }, [svgIcon("plug", 13)]);
        plugWrap.style.animationDelay = delayStr;
        const dotEl = el("span", { class: "gb-act-dot", "aria-hidden": "true" });
        dotEl.style.animationDelay = delayStr;
        const checkSvg = svgIcon("check", 13);
        const checkPath = checkSvg.querySelector?.("path");
        if (checkPath) checkPath.style.animationDelay = delayStr;
        const checkWrap = el("span", { class: "gb-act-check", "aria-hidden": "true" }, [checkSvg]);
        checkWrap.style.animationDelay = delayStr;
        activateContent = [el("span", { class: "gb-act-morph" }, [plugWrap, dotEl, checkWrap])];
      } else if (compactActivated) {
        activateContent = [svgIcon("check", 13)];
      } else {
        activateContent = [
          svgIcon(isActivated ? "check" : "plug", 13),
          el("span", { text: state.activatingConnector ? tr("overlay.barActivating") : tr("overlay.barActivate") }),
        ];
      }
      const activateBtn = el(
        "button",
        {
          type: "button",
          class: compactActivated ? "gb-bar-btn gb-bar-icon-btn" : "gb-bar-btn",
          "data-action": "activate-connector",
          "data-tone": isActivated ? "ok" : "cobalt",
          "data-activated": String(isActivated),
          "data-morphing": isMorphing ? "true" : null,
          disabled: state.activatingConnector,
          title: isActivated
            ? tr("overlay.barActivatedTitle", { name: targetConnName })
            : dash?.capabilities?.sessionTickets
              ? tr("overlay.barActivateWithTicketTitle")
              : tr("overlay.barAttachTitle", { name: targetConnName }),
          "aria-label": isActivated ? tr("overlay.barDeactivateAria", { name: targetConnName }) : tr("overlay.barActivateAria", { name: targetConnName }),
        },
        activateContent
      );
      if (isMorphing) {
        activateBtn.style.animationDelay = `-${(morphElapsed / 1000).toFixed(3)}s`;
      }
      activateBtn.addEventListener("click", (event) => {
        if (!ctx.isTrustedClick(event)) return;
        if (ctx.isConnectorActiveNow()) ctx.triggerDeactivateConnector();
        else ctx.triggerActivateConnector();
      });
      right.append(activateBtn);
      if (dash?.capabilities?.sessionTickets && transport.chatTicket) {
        const fill = el(
          "button",
          {
            type: "button",
            class: "gb-bar-btn gb-bar-icon-btn",
            "data-action": "fill-chat-ticket",
            "aria-label": tr("overlay.barFillTicket"),
            title: tr("overlay.barFillTicketTitle"),
          },
          [svgIcon("key", 13)]
        );
        fill.addEventListener("click", event => {
          if (transport.mode === "extension" && !event.isTrusted) return;
          ctx.fillCurrentChatTicket(location.pathname, state.selectedConnectionId)
            .catch(err => ctx.showToast(err.message, "error"));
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
        const noteTone =
          hasQueuedSteer || (shownNoteCount > 0 && state.noteCountTone === "warn")
            ? "warn"
            : shownNoteCount > 0
              ? "cobalt"
              : null;
        const notesBtn = el(
          "button",
          {
            type: "button",
            class: "gb-bar-btn gb-bar-icon-btn",
            "data-action": "open-notes",
            "data-active": String(state.drawerTab === "notes"),
            "data-tone": noteTone,
            "aria-label": shownNoteCount > 0 ? tr("overlay.barNotesAriaCount", { count: shownNoteCount }) : tr("overlay.drawerNotes"),
            title:
              shownNoteCount > 0
                ? tr("overlay.barNotesTitleCount", { count: shownNoteCount })
                : tr("overlay.barNotesTitle"),
          },
          shownNoteCount > 0
            ? [
                svgIcon("message", 13),
                el("span", {
                  class: "gb-bar-count",
                  "data-tick": countTicking ? "true" : null,
                  text: String(shownNoteCount),
                }),
              ]
            : [svgIcon("message", 13)]
        );
        notesBtn.addEventListener("click", () => openOrToggleDrawer("notes"));
        right.append(notesBtn);
      }

      // 唯一的权限与项目设置入口：用语义图标 + 色彩表达权限状态，文字仅保留项目名（仅会话覆盖时附短标）
      let settingsLabel = tr("overlay.barSettings");
      let settingsIcon = "sliders";
      let settingsTone = null;
      let settingsTitle = tr("overlay.barSettingsTitle");
      if (state.selectedProjectId && dash) {
        const proj = dash.projects.find((p) => p.id === state.selectedProjectId);
        const summary = describePolicySummary(state.policyBaseline || state.policyDraft, proj, dash.plugins ?? []);
        const curSess = ctx.currentChatSession(dash);
        const sessBadge = curSess?.mode && curSess.mode !== "inherit" && SESSION_MODE_BADGE_KEYS[curSess.mode] ? tr(SESSION_MODE_BADGE_KEYS[curSess.mode]) : "";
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
        if (sessBadge) settingsTitle = tr("overlay.barSettingsSessionPrefix", { badge: sessBadge, title: settingsTitle });
      } else if (dash && dash.projects.length === 0 && ctx.canAddWorkspace(dash)) {
        settingsLabel = tr("overlay.addWorkspaceBtn");
        settingsTitle = tr("overlay.barAddFirstWsTitle");
      }
      const hasUpdateDot = ctx.hasPendingUpdateBanner();
      if (hasUpdateDot) {
        const latestLabel = state.updateInfo?.latestTag || `v${state.updateInfo?.latestVersion}`;
        settingsTitle = tr("overlay.barUpdateSuffix", { title: settingsTitle, tag: latestLabel });
      }
      const settingsBtn = el(
        "button",
        {
          type: "button",
          class: "gb-bar-btn",
          "data-action": "open-settings",
          "data-active": String(state.drawerTab === "settings"),
          "data-tone": settingsTone,
          "data-has-update": hasUpdateDot ? "true" : null,
          title: settingsTitle,
          "aria-label": settingsTitle,
        },
        [
          svgIcon(settingsIcon, 13),
          el("span", { class: "gb-bar-btn-text-cap", text: settingsLabel }),
          hasUpdateDot ? el("span", { class: "gb-update-dot", "aria-hidden": "true" }) : null,
        ]
      );
      settingsBtn.addEventListener("click", () => openOrToggleDrawer("settings"));
      right.append(settingsBtn);
    }

    let barNode;
    if (visualIsland) {
      const brandTitle =
        svcState === "offline"
          ? tr("overlay.islandHintOffline")
          : svcState === "error"
            ? tr("overlay.islandHintDisconnected")
            : tr("overlay.islandHintDefault");
      const brandPill = el("span", { class: "gb-brand-pill", title: brandTitle }, [
        el("span", { text: "智枢" }),
      ]);
      const extraChildren = [statusDotEl, statusTextEl, ...midExtras];
      if (right.children.length > 0) {
        extraChildren.push(el("span", { class: "gb-island-sep", "aria-hidden": "true" }), right);
      }
      const islandExtra = el(
        "div",
        {
          class: "gb-island-extra",
          "aria-hidden": String(islandCompact),
        },
        extraChildren
      );
      barNode = el(
        "div",
        {
          class: "gb-bar",
          role: islandCompact ? "button" : null,
          tabindex: islandCompact ? "0" : null,
          "aria-label": islandCompact ? tr("overlay.barAriaCompact") : tr("overlay.barAria"),
          "aria-expanded": String(!islandCompact),
          "data-island": "true",
          "data-island-compact": String(islandCompact),
          "data-shuttle-returning": isShuttleReturning ? "true" : null,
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
      const idleHint =
        canOpenRecordsFromBar && midExtras.length === 0
          ? el("span", { class: "gb-bar-records-hint", "aria-hidden": "true", text: tr("overlay.barRecordsHint") })
          : null;
      const left = el(
        "div",
        {
          class: "gb-bar-left",
          "data-records-trigger": canOpenRecordsFromBar ? "true" : null,
          "data-active": canOpenRecordsFromBar ? String(state.drawerTab === "records") : null,
          role: canOpenRecordsFromBar ? "button" : null,
          tabindex: canOpenRecordsFromBar ? "0" : null,
          title: canOpenRecordsFromBar ? tr("overlay.barRecordsClickTitle") : null,
          "aria-label": canOpenRecordsFromBar ? tr("overlay.viewRecords") : null,
        },
        [
          el("span", { class: "gb-brand-pill" }, [statusDotEl, statusTextEl]),
          ...midExtras,
          idleHint,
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
      const barChildren =
        right.children.length > 0
          ? [left, el("span", { class: "gb-island-sep", "aria-hidden": "true" }), right]
          : [left];
      barNode = el(
        "div",
        {
          class: "gb-bar",
          "data-island": "false",
          "data-island-compact": "false",
        },
        barChildren
      );
    }

    // 光晕三态生命周期：on（柔和点亮） -> fading（1.1s 边旋转边柔和黯淡） -> off（卸载图层零开销）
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
      glowFadeDelay = `-${(inElapsed / 1000).toFixed(3)}s`;
    } else {
      if (state.glowActiveSince && state.lastGlowMeta) {
        state.glowActiveSince = 0;
        state.glowFade = {
          mode: state.lastGlowMeta.mode,
          risk: state.lastGlowMeta.risk,
          startedAt: nowPerf,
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
          glowFadeDelay = `-${(fadeElapsed / 1000).toFixed(3)}s`;
        } else {
          state.glowFade = null;
          state.lastGlowMeta = null;
        }
      }
    }

    const shellChildren = [];
    if (glowPhase !== "off") {
      // 与权限确认卡片共用完全一致的相位同步公式，点亮与黯淡淡出全程不断档
      const durMs = glowMode === "pending" ? 5600 : 3400;
      const orbitDelay = `-${((nowPerf % durMs) / 1000).toFixed(3)}s`;
      const haloOrbit = el("div", { class: "gb-bar-orbit" });
      haloOrbit.style.animationDelay = orbitDelay;
      const ringOrbit = el("div", { class: "gb-bar-orbit" });
      ringOrbit.style.animationDelay = orbitDelay;
      const haloWrap = el("div", { class: "gb-bar-halo", "aria-hidden": "true" }, [haloOrbit]);
      haloWrap.style.animationDelay = glowFadeDelay;
      const ringWrap = el("div", { class: "gb-bar-ring", "aria-hidden": "true" }, [ringOrbit]);
      ringWrap.style.animationDelay = glowFadeDelay;
      if (glowPhase === "fading") {
        barNode.style.animationDelay = glowFadeDelay;
      }
      shellChildren.push(haloWrap, ringWrap);
    }
    shellChildren.push(barNode);

    const shell = el(
      "div",
      {
        class: "gb-bar-shell",
        "data-calling": String(mcpSignal.active),
        "data-glow": glowPhase,
        "data-glow-paused": String(hasPoppedCard),
        "data-call-mode": glowMode,
        "data-risk": glowRisk,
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
    cleanupTimers,
  };
}

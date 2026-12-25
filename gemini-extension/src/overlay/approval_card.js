// @ts-check
/// <reference path="./overlay.d.ts" />
// 审批卡、网页权限确认卡与连接器选择卡渲染及审批/停机提交动作

import { t as tr } from "../i18n.js";
import { el, formatAction, formatRemaining, isHighRiskItem } from "../renderers.js";
import { normalizeConnectorName } from "./connector_editor.js";
import { actionIconName, summarizeDiff, svgIcon } from "./icons_and_utils.js";

/**
 * 创建审批卡片与连接器选择卡控制器。
 * @param {OverlayContext} ctx
 */
export function createApprovalCardController(ctx) {
  const { state, transport } = ctx;

  function activeApprovals() {
    return state.approvals.filter((/** @type {OverlayApproval} */ a) => a.status === "pending" || a.status === "running");
  }

  /**
   * @param {OverlayApproval} item
   * @param {string} decision
   */
  async function submitDecision(item, decision) {
    if (!item || state.decidingIds.has(item.id)) return;
    state.allowMenuItemId = null;
    state.decidingIds.add(item.id);
    ctx.renderTop();
    try {
      const updated = await transport.decideApproval(item.id, decision);
      const idx = state.approvals.findIndex((/** @type {OverlayApproval} */ x) => x.id === item.id);
      if (idx >= 0 && updated) state.approvals[idx] = updated;

      await ctx.refreshAll(decision === "allow_all" || decision === "allow_similar", true);
      ctx.ensureRunningPoll();
    } catch (error) {
      const err = /** @type {Error & { message?: string, code?: string }} */ (error);
      if (err?.code === "already_decided" || err?.code === "revision_conflict") {
        ctx.showToast(err?.message || tr("overlay.errStateUpdated"), "error");
        await ctx.refreshAll(false, true);
      } else {
        ctx.showToast(err?.message || tr("overlay.errOpFailed"), "error");
      }
    } finally {
      state.decidingIds.delete(item.id);
      ctx.renderAll();
    }
  }

  /** @param {string} callId */
  async function submitStopCall(callId) {
    if (!callId || state.stoppingCallIds.has(callId) || typeof transport.stopCall !== "function") return;
    state.stoppingCallIds.add(callId);
    ctx.renderAll();
    try {
      await transport.stopCall(callId);
      ctx.showToast(tr("overlay.toastCmdStopped"));
      await ctx.refreshAll(false, true);
    } catch (error) {
      const err = /** @type {Error & { message?: string }} */ (error);
      if (error?.code === "not_found" || error?.code === "already_finished") {
        await ctx.refreshAll(false, true);
      } else {
        ctx.showToast(err?.message || tr("overlay.errStopCmdFailed"), "error");
      }
    } finally {
      state.stoppingCallIds.delete(callId);
      ctx.renderAll();
    }
  }

  /** @param {string} diffText */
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
    const actionTitle = formatAction(item.action, item.actionLabel);
    const shouldAnimateEnter = state.lastAnimatedApprovalId !== item.id;
    state.lastAnimatedApprovalId = item.id;

    const durMs = item.status === "running" ? 3400 : 5600;
    const delayStr = `-${((performance.now() % durMs) / 1000).toFixed(3)}s`;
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
        "aria-label": tr("overlay.approvalAria", { title: actionTitle }),
      },
      [
        el("div", { class: "gb-approval-halo", "aria-hidden": "true" }, [haloOrbit]),
        el("div", { class: "gb-approval-ring", "aria-hidden": "true" }, [ringOrbit]),
        inner,
      ]
    );

    const headRight = el("div", { class: "gb-apr-right" });
    const remainSec = Math.ceil((Date.parse(item.expiresAt) - Date.now()) / 1000);
    if (item.status === "pending" && Number.isFinite(remainSec) && remainSec <= 60) {
      headRight.append(
        el("span", {
          class: "gb-chip",
          "data-tone": "warn",
          "data-countdown-for": item.id,
          "data-expires-at": item.expiresAt,
          text: formatRemaining(item.expiresAt),
        })
      );
    }

    if (queue.length > 1) {
      const prevBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.prevItem"), "aria-label": tr("overlay.prevItem") }, [
        svgIcon("chevLeft", 13),
      ]);
      prevBtn.addEventListener("click", () => {
        state.approvalIndex = (state.approvalIndex - 1 + queue.length) % queue.length;
        ctx.renderTop();
      });
      const nextBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.nextItem"), "aria-label": tr("overlay.nextItem") }, [
        svgIcon("chevRight", 13),
      ]);
      nextBtn.addEventListener("click", () => {
        state.approvalIndex = (state.approvalIndex + 1) % queue.length;
        ctx.renderTop();
      });
      headRight.append(
        el("div", { class: "gb-pager" }, [
          prevBtn,
          el("span", { class: "gb-pager-num", text: `${state.approvalIndex + 1}/${queue.length}` }),
          nextBtn,
        ])
      );
    }

    const collapseBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.collapse"), "aria-label": tr("overlay.collapse") }, [
      svgIcon("minus", 14),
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
            svgIcon(actionIconName(item.action), 13),
          ]),
          el("h3", {
            class: "gb-apr-title",
            text: isRunning ? tr("overlay.approvalRunning", { title: actionTitle }) : tr("overlay.approvalAsk", { title: actionTitle }),
          }),
        ]),
        headRight,
      ])
    );

    const cmdBox = el("div", { class: "gb-cmd-box" });
    if (typeof item.command === "string" && item.command.trim()) {
      cmdBox.append(
        el("div", { class: "gb-cmd-code" }, [
          el("span", { class: "gb-cmd-prompt", text: "$", "aria-hidden": "true" }),
          el("span", { text: item.command }),
        ])
      );
      if (item.cwd) {
        cmdBox.append(el("div", { class: "gb-cmd-cwd", text: tr("overlay.cmdCwd", { cwd: item.cwd }) }));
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
          "aria-expanded": String(diffOpen),
        },
        [
          el("span", { text: diffOpen ? tr("overlay.hideDiff") : tr("overlay.viewDiff", { add: stat.add, del: stat.del }) }),
          chev,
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
      const stoppableActive = (state.dashboard?.activeCalls ?? []).find((/** @type {OverlayActiveCall} */ c) => c?.stoppable && c.approvalId === item.id);
      const runningControls = [
        el("div", { class: "gb-running-inline", role: "status", "aria-live": "polite" }, [
          el("span", { class: "gb-spinner", "aria-hidden": "true" }),
          el("span", { text: tr("overlay.runningBadge") }),
        ]),
      ];
      if (stoppableActive && typeof transport.stopCall === "function") {
        const stopping = state.stoppingCallIds.has(stoppableActive.id);
        const stopBtn = el("button", {
          type: "button",
          class: "gb-btn-danger",
          disabled: stopping,
          title: tr("overlay.stopCmdTitle"),
          text: stopping ? tr("overlay.stopping") : tr("overlay.stop"),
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
          el("div", { class: "gb-apr-actions" }, runningControls),
        ])
      );
      return card;
    }

    const allowOnceBtn = el("button", {
      type: "button",
      class: "gb-btn-primary",
      disabled: busy,
      text: busy ? tr("overlay.processing") : tr("overlay.allowOnce"),
    });
    allowOnceBtn.addEventListener("click", (event) => {
      if (!ctx.isTrustedClick(event)) return;
      submitDecision(item, "allow_once");
    });

    const rawAllowOpts = Array.isArray(item.allowOptions)
      ? item.allowOptions.filter((/** @type {OverlayAllowOption} */ o) => o && typeof o.decision === "string" && typeof o.label === "string")
      : [];

    let allowMultiControl;
    if (rawAllowOpts.length >= 2) {
      const savedChoice = state.allowChoiceById.get(item.id);
      const selectedOpt = rawAllowOpts.find((/** @type {OverlayAllowOption} */ o) => o.decision === savedChoice) || rawAllowOpts[0];
      const menuOpen = state.allowMenuItemId === item.id;

      const splitMain = el("button", {
        type: "button",
        class: "gb-split-main",
        disabled: busy,
        title: selectedOpt.hint || selectedOpt.label,
        "data-decision": selectedOpt.decision,
        text: selectedOpt.label,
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
          title: tr("overlay.allowScopeTitle"),
          "aria-label": tr("overlay.allowScopeAria"),
          "aria-haspopup": "menu",
          "aria-expanded": String(menuOpen),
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
        el("div", { class: "gb-split-btn" }, [splitMain, splitCaret]),
      ]);

      if (menuOpen) {
        const menu = el("div", { class: "gb-split-menu", role: "menu", "aria-label": tr("overlay.allowScopeMenuAria") });
        for (const opt of rawAllowOpts) {
          const picked = opt.decision === selectedOpt.decision;
          const optBtn = el(
            "button",
            {
              type: "button",
              class: "gb-split-opt",
              role: "menuitemradio",
              "aria-checked": String(picked),
              "data-decision": opt.decision,
            },
            [
              el("span", { class: "gb-split-opt-body" }, [
                el("span", { class: "gb-split-opt-title", text: opt.label }),
                opt.hint ? el("span", { class: "gb-split-opt-hint", text: opt.hint }) : null,
              ]),
              picked ? el("span", { class: "gb-split-check", "aria-hidden": "true" }, [svgIcon("check", 12)]) : null,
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
        text: onlyOpt.label,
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
      text: tr("overlay.deny"),
    });
    denyBtn.addEventListener("click", (event) => {
      if (!ctx.isTrustedClick(event)) return;
      submitDecision(item, "deny");
    });

    inner.append(
      el("div", { class: "gb-apr-foot" }, [
        leftFoot,
        el("div", { class: "gb-apr-actions" }, [allowOnceBtn, allowMultiControl, denyBtn]),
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
    const delayStr = `-${((performance.now() % durMs) / 1000).toFixed(3)}s`;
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
        "aria-label": tr("overlay.webConsentAria", { title: cardData.title }),
      },
      [
        el("div", { class: "gb-approval-halo", "aria-hidden": "true" }, [haloOrbit]),
        el("div", { class: "gb-approval-ring", "aria-hidden": "true" }, [ringOrbit]),
        inner,
      ]
    );

    const headRight = el("div", { class: "gb-apr-right" }, [
      el("span", { class: "gb-chip", "data-tone": highRisk ? "danger" : "warn", text: tr("overlay.webConsentBadge") }),
    ]);

    if (queue.length > 1) {
      const prevBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.prevItem"), "aria-label": tr("overlay.prevItem") }, [
        svgIcon("chevLeft", 13),
      ]);
      prevBtn.addEventListener("click", () => {
        state.webConsentIndex = (state.webConsentIndex - 1 + queue.length) % queue.length;
        ctx.renderTop();
      });
      const nextBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.nextItem"), "aria-label": tr("overlay.nextItem") }, [
        svgIcon("chevRight", 13),
      ]);
      nextBtn.addEventListener("click", () => {
        state.webConsentIndex = (state.webConsentIndex + 1) % queue.length;
        ctx.renderTop();
      });
      headRight.append(
        el("div", { class: "gb-pager" }, [
          prevBtn,
          el("span", { class: "gb-pager-num", text: `${state.webConsentIndex + 1}/${queue.length}` }),
          nextBtn,
        ])
      );
    }

    const collapseBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.collapse"), "aria-label": tr("overlay.collapse") }, [
      svgIcon("minus", 14),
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
            svgIcon(highRisk ? "alert" : "cloud", 13),
          ]),
          el("h3", { class: "gb-apr-title", text: cardData.title }),
        ]),
        headRight,
      ])
    );

    const cmdBox = el("div", { class: "gb-cmd-box" });
    if (cardData.source) {
      cmdBox.append(el("div", { class: "gb-cmd-path", text: cardData.source }));
    }
    const subText = cardData.detailText || tr("overlay.webConsentFallbackBody");
    cmdBox.append(el("p", { class: "gb-cmd-impact", text: subText }));
    inner.append(cmdBox);

    const hostEl = cardData.hideEl || cardData.cardEl;
    const isRevealed = Boolean(hostEl && state.revealedCardEls.has(hostEl));
    const leftFoot = el("div", { class: "gb-apr-left" });
    const locateBtn = el("button", {
      type: "button",
      class: "gb-link-btn",
      text: isRevealed ? tr("overlay.webConsentHideOrig") : tr("overlay.webConsentShowOrig"),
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
        text: cardData.buttons.onceEl ? tr("overlay.allowOnce") : tr("overlay.webConsentAllow"),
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
        text: tr("overlay.webConsentAlwaysAllow"),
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
        text: tr("overlay.deny"),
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

    const closeBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.closeEsc"), "aria-label": tr("overlay.close") }, [
      svgIcon("close", 14),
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
            text: picker.candidates.length > 0 ? tr("overlay.pickerSelectTitle") : tr("overlay.pickerVerifyTitle"),
          }),
        ]),
        closeBtn,
      ]),
    ]);

    if (picker.error) {
      card.append(el("p", { class: "gb-connector-picker-sub", style: "color:var(--warn);", text: picker.error }));
    } else {
      card.append(
        el("p", {
          class: "gb-connector-picker-sub",
          text: tr("overlay.pickerDesc"),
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
          text: name,
        });
        chipBtn.addEventListener("click", () => {
          ctx.setConnectorName(name);
          ctx.triggerActivateConnector(name);
        });
        chips.append(chipBtn);
      }
      card.append(chips);
    }

    const input = /** @type {HTMLInputElement} */ (
      el("input", {
        type: "text",
        class: "gb-ws-input",
        value: picker.draft ?? ctx.effectiveConnectorName(),
        placeholder: tr("overlay.pickerPlaceholder", { name: ctx.defaultConnectorName }),
        "aria-label": tr("overlay.pickerAria"),
        "data-field": "connector-picker-name",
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
      text: tr("overlay.pickerSaveActivate"),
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
    renderConnectorPickerCard,
  };
}

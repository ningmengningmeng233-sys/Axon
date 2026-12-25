// @ts-check
/// <reference path="./overlay.d.ts" />
// 抽屉视图模块：设置抽屉、历史记录抽屉、安装配对引导、风险确认框、添加工作区表单与版本提示

import { LANG_OPTIONS, getLangPref, setLangPref, t as tr } from "../i18n.js";
import {
  describePolicySummary,
  el,
  formatAction,
  formatInstallCommand,
  formatTime,
  isWindowsPlatform,
  sampleProjectPath,
} from "../renderers.js";
import { normalizeConnectorName } from "./connector_editor.js";
import { svgIcon } from "./icons_and_utils.js";
import {
  POLICY_LINKS,
  SESSION_MODE_BADGE_KEYS,
  SESSION_MODE_OPTIONS,
  STATUS_META,
  TRI_OPTIONS,
} from "./overlay_bus.js";
import { sanitizeCommandPrefixes, supportsCommandPolicy } from "./policy.js";

/**
 * 创建抽屉与引导视图控制器。
 * @param {OverlayContext} ctx
 */
export function createDrawerViewsController(ctx) {
  const { state, transport } = ctx;

  function renderUpdateBannerNode() {
    if (!ctx.hasPendingUpdateBanner()) return null;
    const info = state.updateInfo;
    const latestLabel = info.latestTag || `v${info.latestVersion}`;
    const curLabel = info.currentVersion ? tr("overlay.updateCurrentVer", { ver: info.currentVersion }) : "";
    const dismissBtn = el("button", {
      type: "button",
      class: "gb-btn-ghost",
      "data-action": "dismiss-update",
      text: tr("overlay.updateDismiss"),
    });
    dismissBtn.addEventListener("click", () => {
      ctx.saveDismissedUpdateVersion(info.latestVersion);
      ctx.renderBottom();
      ctx.renderTop();
    });
    return el("div", { class: "gb-update-banner", "data-section": "repo-update-banner" }, [
      el("div", { class: "gb-update-banner-head" }, [
        el("h4", { class: "gb-update-banner-title", text: tr("overlay.updateFound", { tag: latestLabel }) }),
        curLabel ? el("span", { class: "gb-update-banner-ver", text: curLabel }) : null,
      ]),
      info.summary ? el("p", { class: "gb-update-banner-sub", text: info.summary }) : null,
      el("div", { class: "gb-update-banner-actions" }, [
        info.releaseUrl
          ? el("a", {
              class: "gb-update-link-btn",
              "data-action": "open-release",
              href: info.releaseUrl,
              target: "_blank",
              rel: "noopener noreferrer",
              text: tr("overlay.updateGoGithub"),
            })
          : null,
        dismissBtn,
      ]),
    ]);
  }

  function renderVersionFooterNode() {
    const info = state.updateInfo;
    const curVer = info?.currentVersion || ctx.localExtensionVersion();
    const verLabel = curVer ? `v${curVer}` : tr("overlay.verLocal");
    let statusText = "";
    if (state.updateChecking) {
      statusText = tr("overlay.verChecking");
    } else if (info?.hasUpdate && info.latestVersion) {
      statusText = tr("overlay.verNewAvailable", { tag: info.latestTag || `v${info.latestVersion}` });
    } else if (info?.ok === true) {
      statusText = tr("overlay.verUpToDate");
    } else if (info?.ok === false) {
      statusText = tr("overlay.verFailed");
    }

    const actions = [];
    if (typeof transport.checkUpdate === "function") {
      const checkBtn = el("button", {
        type: "button",
        class: "gb-version-link",
        "data-action": "check-repo-update",
        disabled: state.updateChecking,
        text: state.updateChecking ? tr("overlay.verChecking") : tr("overlay.verCheckBtn"),
      });
      checkBtn.addEventListener("click", () => {
        ctx.checkForRepoUpdate({ force: true, quiet: false });
      });
      actions.push(checkBtn);
    }

    return el("div", { class: "gb-version-foot", "data-section": "repo-version-footer" }, [
      el("span", {
        class: "gb-version-meta",
        text: statusText ? `智枢 ${verLabel} · ${statusText}` : `智枢 ${verLabel}`,
      }),
      actions.length > 0 ? el("span", { class: "gb-version-actions" }, actions) : null,
    ]);
  }

  function renderTri(value, disabled, onPick) {
    const grp = el("div", { class: "gb-tri", role: "radiogroup" });
    for (const o of TRI_OPTIONS) {
      const b = el("button", {
        type: "button",
        class: "gb-tri-btn",
        role: "radio",
        "aria-checked": String(value === o.value),
        "data-v": o.value,
        disabled,
        text: tr(o.labelKey),
      });
      b.addEventListener("click", () => {
        if (!disabled && value !== o.value) onPick(o.value);
      });
      grp.append(b);
    }
    return grp;
  }

  function buildSkipWebPolicyBlocks() {
    const tipBlock = el("div", { class: "gb-risk-tip" }, [
      el("strong", { text: tr("overlay.officialAuthTitle") }),
      el("p", {
        text: tr("overlay.officialAuthBody"),
      }),
    ]);

    const policyLink = (item) =>
      el("a", {
        href: item.href,
        target: "_blank",
        rel: "noopener noreferrer",
        text: tr(item.labelKey),
      });

    const warnBlock = el("div", { class: "gb-risk-warning" }, [
      el("strong", { text: tr("overlay.platformRiskTitle") }),
      el("p", {}, [
        tr("overlay.platformRiskBefore"),
        policyLink(POLICY_LINKS[0]),
        tr("overlay.platformRiskOr"),
        policyLink(POLICY_LINKS[1]),
        tr("overlay.platformRiskAfter"),
      ]),
    ]);

    return [tipBlock, warnBlock];
  }

  function renderRiskConfirmBox() {
    const req = state.riskConfirm;
    const isLocalAll = req.kind === "auto_all";
    const box = el("div", { class: "gb-risk-confirm", role: "alertdialog", "aria-label": tr("overlay.riskConfirmAria") });
    box.append(
      el("div", { class: "gb-risk-head" }, [
        el("span", { class: "gb-icon-badge", "data-tone": "danger" }, [svgIcon("alert", 14)]),
        el("h4", {
          class: "gb-risk-title",
          text: isLocalAll ? tr("overlay.riskTitleAutoAll") : tr("overlay.riskTitleSkipWeb"),
        }),
      ]),
      el("p", {
        class: "gb-risk-msg",
        text: isLocalAll ? tr("overlay.riskPromptLocal") : tr("overlay.riskPromptCloud"),
      }),
      ...buildSkipWebPolicyBlocks()
    );

    const checkbox = document.createElement("input");
    checkbox.type = "checkbox";
    checkbox.checked = Boolean(req.checked);

    const checkLabel = el(
      "label",
      { class: "gb-risk-check", "data-checked": String(Boolean(req.checked)) },
      [checkbox, el("span", { text: tr("overlay.riskCheckText") })]
    );

    const cancelBtn = el("button", { type: "button", class: "gb-btn-ghost", text: tr("overlay.cancel") });
    cancelBtn.addEventListener("click", () => {
      state.riskConfirm = null;
      ctx.renderTop();
    });

    const confirmBtn = el("button", {
      type: "button",
      class: "gb-btn-danger-solid",
      disabled: !req.checked,
      text: tr("overlay.confirm"),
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

    box.append(checkLabel, el("div", { class: "gb-risk-foot" }, [cancelBtn, confirmBtn]));
    return box;
  }

  function renderWorkspaceAddBox() {
    const formState = state.workspaceAddForm;
    const win = isWindowsPlatform();
    const form = el("form", {
      class: "gb-ws-box",
      role: "dialog",
      "aria-label": tr("overlay.wsAddTitle"),
      novalidate: "novalidate",
    });

    form.append(
      el("div", { class: "gb-ws-head" }, [
        el("div", { class: "gb-ws-head-main" }, [
          el("span", { class: "gb-icon-badge", "data-tone": "cobalt" }, [svgIcon("folder", 14)]),
          el("h4", { class: "gb-ws-title", text: tr("overlay.wsAddTitle") }),
        ]),
      ]),
      el("p", {
        class: "gb-ws-hint",
        text: tr("overlay.wsAddDesc"),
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
    nameInput.placeholder = tr("overlay.wsNamePlaceholder");
    nameInput.value = formState.name || "";
    nameInput.disabled = Boolean(formState.submitting);

    const defCheckbox = document.createElement("input");
    defCheckbox.type = "checkbox";
    defCheckbox.setAttribute("data-field", "workspace-default");
    defCheckbox.checked = Boolean(formState.makeDefault);
    defCheckbox.disabled = Boolean(formState.submitting);

    const defLabel = el(
      "label",
      { class: "gb-ws-check", "data-checked": String(Boolean(formState.makeDefault)) },
      [defCheckbox, el("span", { text: tr("overlay.wsSetDefault") })]
    );

    const cancelBtn = el("button", {
      type: "button",
      class: "gb-btn-ghost",
      disabled: Boolean(formState.submitting),
      text: tr("overlay.cancel"),
    });
    cancelBtn.addEventListener("click", () => {
      if (state.workspaceAddForm?.submitting) return;
      state.workspaceAddForm = null;
      ctx.renderAll();
    });

    const submitBtn = el("button", {
      type: "submit",
      class: "gb-btn-primary",
      "data-action": "submit-workspace-add",
      disabled: Boolean(formState.submitting) || !String(formState.path || "").trim(),
      text: formState.submitting ? tr("overlay.wsAdding") : tr("overlay.wsAddTitle"),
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
      el("label", { class: "gb-ws-field" }, [
        el("span", { class: "gb-ws-label", text: tr("overlay.wsPathLabel") }),
        pathInput,
      ]),
      el("label", { class: "gb-ws-field" }, [
        el("span", { class: "gb-ws-label", text: tr("overlay.wsNameLabel") }),
        nameInput,
      ]),
      defLabel
    );

    if (formState.error) {
      form.append(el("div", { class: "gb-ws-error", role: "alert", text: formState.error }));
    }

    form.append(el("div", { class: "gb-ws-foot" }, [cancelBtn, submitBtn]));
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
      introText = hasPublicOrigin
        ? tr("overlay.setupReadyDesc")
        : tr("overlay.setupLocalOnlyDesc");
      statusHint = hasPublicOrigin
        ? tr("overlay.setupReadyStatus")
        : tr("overlay.setupLocalOnlyStatus");
      steps = hasPublicOrigin
        ? [
            {
              num: "1",
              title: tr("overlay.setupStepCopyMcp"),
              cmd: `${origin.replace(/\/$/, "")}/mcp`,
            },
            {
              num: "2",
              title: tr("overlay.setupStepPairCode"),
              cmd: tr("overlay.setupCmdApprove"),
            },
          ]
        : [
            {
              num: "1",
              title: tr("overlay.setupStepTunnelA"),
              cmd: tr("overlay.setupCmdServeOrigin"),
            },
            {
              num: "2",
              title: tr("overlay.setupStepReverseProxyB"),
              cmd: tr("overlay.setupCmdServeOrigin"),
            },
            {
              num: "3",
              title: tr("overlay.setupStepPairCode"),
              cmd: tr("overlay.setupCmdApprove"),
            },
          ];
    } else if (isOfflineOnly) {
      introText =
        tr("overlay.setupOfflineDesc");
      statusHint = tr("overlay.setupOfflineStatus");
      steps = [
        { num: "1", title: tr("overlay.setupOfflineStep1"), cmd: tr("overlay.setupCmdServeOrigin") },
        { num: "2", title: tr("overlay.setupOfflineStep2"), cmd: tr("overlay.setupCmdApprove") },
      ];
    } else {
      introText =
        tr("overlay.setupNotInstalledDesc");
      statusHint = state.transportError || tr("overlay.setupNotInstalledStatus");
      steps = [
        { num: "1", title: tr("overlay.setupNotInstalledStep1"), cmd: step1Cmd },
        { num: "2", title: tr("overlay.setupNotInstalledStep2"), cmd: sampleProj },
        { num: "3", title: tr("overlay.setupNotInstalledStep3"), cmd: tr("overlay.setupCmdApprove") },
      ];
    }

    const wrap = el("div", { class: "gb-setup" }, [
      el("p", {
        class: "gb-setup-intro",
        text: introText,
      }),
    ]);

    const list = el("div", { class: "gb-setup-list" });
    for (const s of steps) {
      const copyBtn = el("button", { type: "button", class: "gb-copy-btn", text: tr("overlay.copy") });
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(s.cmd);
          copyBtn.textContent = tr("overlay.copied");
          setTimeout(() => {
            copyBtn.textContent = tr("overlay.copy");
          }, 1600);
        } catch {
          ctx.showToast(tr("overlay.copyManual"), "error");
        }
      });
      list.append(
        el("div", { class: "gb-setup-step" }, [
          el("div", { class: "gb-setup-head" }, [
            el("span", { class: "gb-setup-num", text: s.num }),
            el("span", { class: "gb-setup-title", text: s.title }),
          ]),
          el("div", { class: "gb-setup-cmd-row" }, [
            el("code", { class: "gb-setup-cmd", text: s.cmd }),
            copyBtn,
          ]),
        ])
      );
    }
    wrap.append(list);

    const retryBtn = el("button", {
      type: "button",
      class: "gb-btn-primary",
      disabled: state.loading,
      text: state.loading ? tr("overlay.checking") : tr("overlay.recheckConn"),
    });
    retryBtn.addEventListener("click", () => ctx.refreshAll(true, false));

    wrap.append(
      el("div", { class: "gb-setup-foot" }, [
        el("span", {
          style: "font-size:11.5px;color:var(--ink-muted);",
          text: statusHint,
        }),
        retryBtn,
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
    const needsPair =
      svcReady &&
      state.dashboard?.enforcement === "active" &&
      (state.dashboard?.connections?.length ?? 0) === 0;
    // 若原先打开着安装/配对引导抽屉，重新检测后已在线且已配对，则自动无缝切到权限设置
    if (state.drawerTab === "setup" && svcReady && !needsPair) {
      state.drawerTab = "settings";
    }
    const isSetup = state.drawerTab === "setup";
    const isSettings = state.drawerTab === "settings";
    const isNotes = state.drawerTab === "notes";
    const drawerTitle = isSetup
      ? needsPair
        ? tr("overlay.drawerSetupPair")
        : tr("overlay.drawerSetupConnect")
      : isSettings
        ? tr("overlay.drawerSettings")
        : isNotes
          ? tr("overlay.drawerNotes")
          : tr("overlay.drawerRecords");
    const drawer = el("section", {
      class: "gb-drawer",
      role: "dialog",
      "aria-label": drawerTitle,
      "data-animate": animateDrawer ? "true" : null,
    });

    const dash = state.dashboard;
    const titleWrap = el("div", { class: "gb-drawer-title" }, [
      svgIcon(isSetup ? "terminal" : isSettings ? "sliders" : isNotes ? "message" : "clock", 14),
      el("span", { text: drawerTitle }),
    ]);

    const allowWorkspaceAdd = ctx.canAddWorkspace(dash);
    const allowWorkspaceRemove = ctx.canRemoveWorkspace(dash);
    const hasInteractiveProjectMenu = Boolean(
      isSettings &&
        dash &&
        dash.service?.state === "ready" &&
        (dash.projects.length > 1 || (dash.projects.length === 1 && (allowWorkspaceAdd || allowWorkspaceRemove)))
    );

    if (hasInteractiveProjectMenu) {
      const chev = svgIcon("chevRight", 11, "gb-chev");
      chev.setAttribute("data-open", String(state.projectMenuOpen));
      const trigger = el(
        "button",
        {
          type: "button",
          class: "gb-proj-trigger",
          "aria-haspopup": "listbox",
          "aria-expanded": String(state.projectMenuOpen),
          "aria-label": allowWorkspaceAdd ? tr("overlay.switchWorkspaceAria") : tr("overlay.switchProjectAria"),
        },
        [el("span", { text: state.selectedProjectId || dash.projects[0]?.id || "" }), chev]
      );
      trigger.addEventListener("click", () => {
        state.projectMenuOpen = !state.projectMenuOpen;
        if (!state.projectMenuOpen) state.removingProjectConfirmId = null;
        ctx.renderTop();
      });

      const wrap = el("div", { class: "gb-select-wrap" }, [trigger]);
      if (state.projectMenuOpen) {
        const menu = el("div", { class: "gb-proj-menu", role: "listbox", "aria-label": tr("overlay.selectWorkspaceAria") });
        for (const p of dash.projects) {
          const selected = p.id === state.selectedProjectId;
          const confirmingThis = allowWorkspaceRemove && state.removingProjectConfirmId === p.id;
          const busyRemovingThis = state.removingProjectId === p.id;
          if (confirmingThis) {
            const confirmBtn = el("button", {
              type: "button",
              class: "gb-proj-confirm-ok",
              "data-action": "confirm-workspace-remove",
              "data-project-id": p.id,
              disabled: busyRemovingThis,
              title: tr("overlay.removeWsConfirmTitle"),
              text: busyRemovingThis ? tr("overlay.removing") : tr("overlay.confirmRemove"),
            });
            confirmBtn.addEventListener("click", (ev) => {
              ev.stopPropagation();
              ctx.confirmRemoveWorkspace(p.id);
            });
            const cancelBtn = el("button", {
              type: "button",
              class: "gb-proj-confirm-cancel",
              "data-action": "cancel-workspace-remove",
              disabled: busyRemovingThis,
              text: tr("overlay.cancel"),
            });
            cancelBtn.addEventListener("click", (ev) => {
              ev.stopPropagation();
              state.removingProjectConfirmId = null;
              ctx.renderTop();
            });
            menu.append(
              el("div", { class: "gb-proj-confirm-row", role: "group", "aria-label": tr("overlay.removeWsAria", { id: p.id }) }, [
                el("span", {
                  class: "gb-proj-confirm-text",
                  title: tr("overlay.removeWsPromptTitle", { id: p.id }),
                  text: tr("overlay.removeWsPrompt", { id: p.id }),
                }),
                el("div", { class: "gb-proj-confirm-acts" }, [confirmBtn, cancelBtn]),
              ])
            );
            continue;
          }

          const item = el(
            "button",
            {
              type: "button",
              class: "gb-proj-item",
              role: "option",
              "aria-selected": String(selected),
              title: p.path || p.id,
            },
            [
              el("span", { class: "gb-proj-item-main" }, [
                el("span", { class: "gb-proj-item-name", text: p.id }),
                p.isDefault ? el("span", { class: "gb-proj-default", text: tr("overlay.defaultBadge") }) : null,
              ]),
              selected ? el("span", { class: "gb-chip-dot" }) : null,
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
            const delBtn = el(
              "button",
              {
                type: "button",
                class: "gb-proj-del-btn",
                "data-action": "request-workspace-remove",
                "data-project-id": p.id,
                disabled: Boolean(state.removingProjectId),
                title: tr("overlay.removeWsBtnTitle", { id: p.id }),
                "aria-label": tr("overlay.removeWsBtnAria", { id: p.id }),
              },
              [svgIcon("trash", 12)]
            );
            delBtn.addEventListener("click", (ev) => {
              ev.stopPropagation();
              state.removingProjectConfirmId = p.id;
              ctx.renderTop();
            });
            menu.append(el("div", { class: "gb-proj-row" }, [item, delBtn]));
          }
        }
        if (allowWorkspaceAdd) {
          menu.append(el("div", { class: "gb-proj-sep", role: "separator" }));
          const addItem = el(
            "button",
            {
              type: "button",
              class: "gb-proj-item gb-proj-add",
              "data-action": "open-workspace-add",
            },
            [el("span", { text: tr("overlay.addWorkspaceBtn") })]
          );
          addItem.addEventListener("click", () => ctx.openWorkspaceAddForm());
          menu.append(addItem);
        }
        wrap.append(menu);
      }
      titleWrap.append(wrap);
    } else if (isSettings && dash && dash.service?.state === "ready" && dash.projects.length === 0 && allowWorkspaceAdd && !state.workspaceAddForm) {
      const addTrigger = el(
        "button",
        {
          type: "button",
          class: "gb-proj-trigger",
          "data-accent": "cobalt",
          "data-action": "open-workspace-add",
          "aria-label": tr("overlay.wsAddTitle"),
        },
        [el("span", { text: tr("overlay.addWorkspaceBtn") })]
      );
      addTrigger.addEventListener("click", () => ctx.openWorkspaceAddForm());
      titleWrap.append(addTrigger);
    } else if (isSettings && state.selectedProjectId) {
      titleWrap.append(el("span", { class: "gb-chip", text: state.selectedProjectId }));
    }

    const headActions = [];
    if (isSettings && svcReady && !needsPair) {
      const recordsSwitchBtn = el(
        "button",
        {
          type: "button",
          class: "gb-mini-btn",
          "data-action": "open-records-drawer",
          title: tr("overlay.viewRecords"),
          "aria-label": tr("overlay.viewRecords"),
        },
        [svgIcon("clock", 14)]
      );
      recordsSwitchBtn.addEventListener("click", () => ctx.openOrToggleDrawer("records"));
      headActions.push(recordsSwitchBtn);
    }

    const closeBtn = el("button", { type: "button", class: "gb-mini-btn", title: tr("overlay.closeEsc"), "aria-label": tr("overlay.close") }, [
      svgIcon("close", 14),
    ]);
    closeBtn.addEventListener("click", () => {
      ctx.closeDrawerWithSmoothIsland();
    });
    headActions.push(closeBtn);

    drawer.append(
      el("div", { class: "gb-drawer-head" }, [
        titleWrap,
        headActions.length > 1
          ? el("div", { style: "display:inline-flex;align-items:center;gap:4px;" }, headActions)
          : closeBtn,
      ])
    );
    const body = el("div", { class: "gb-drawer-body" });

    if (isSetup || state.transportError) {
      body.append(renderSetupGuideContent());
    } else if (!dash) {
      body.append(el("div", { class: "gb-empty", text: tr("overlay.loading") }));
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
          const addBtn = el(
            "button",
            {
              type: "button",
              class: "gb-btn-primary",
              "data-action": "open-workspace-add",
            },
            [el("span", { text: tr("overlay.addWorkspaceBtn") })]
          );
          addBtn.addEventListener("click", () => ctx.openWorkspaceAddForm());
          body.append(
            el("div", { class: "gb-empty-box" }, [
              el("div", { class: "gb-empty-title", text: tr("overlay.noWsTitle") }),
              el("p", {
                class: "gb-empty-sub",
                text: tr("overlay.noWsDesc"),
              }),
              addBtn,
            ])
          );
        } else {
          body.append(el("div", { class: "gb-empty", text: tr("overlay.noProjectHint", { path: sampleProjectPath() }) }));
        }
      } else if (!notInstalled && dash.connections.length === 0) {
        body.append(renderSetupGuideContent());
      } else if (state.riskConfirm) {
        // 统一的风险勾选确认页（打钩后才可点确认）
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
          const seg = el("div", { class: "gb-session-seg", role: "group", "aria-label": tr("overlay.sessionPermTitle") });
          for (const opt of SESSION_MODE_OPTIONS) {
            const btn = el("button", {
              type: "button",
              class: "gb-session-seg-btn",
              "data-action": "session-mode",
              "data-mode": opt.value,
              "aria-pressed": String(curMode === opt.value),
              disabled: !canSwitch,
              text: tr(opt.labelKey),
            });
            btn.addEventListener("click", () => {
              if (opt.value !== curMode) ctx.submitSessionMode(opt.value);
            });
            seg.append(btn);
          }
          body.append(
            el("div", { class: "gb-session-box", "data-section": "session-mode" }, [
              el("div", { class: "gb-session-head" }, [
                el("h4", { class: "gb-session-title", text: tr("overlay.sessionPermTitle") }),
                curSess && curMode !== "inherit"
                  ? el("span", {
                      class: "gb-chip",
                      "data-tone": curMode === "disabled" ? "danger" : "cobalt",
                      text: SESSION_MODE_BADGE_KEYS[curMode] ? tr(SESSION_MODE_BADGE_KEYS[curMode]) : curMode,
                    })
                  : null,
              ]),
              seg,
              el("p", {
                class: "gb-session-hint",
                text: curSess
                  ? tr("overlay.sessionPermDescActive")
                  : tr("overlay.sessionPermDescNoTicket"),
              }),
            ])
          );
        }

        if (!policyEditable) {
          const summaryText = summary.detail
            ? tr("overlay.activePolicyWithDetail", { label: summary.label, detail: summary.detail })
            : tr("overlay.activePolicy", { label: summary.label });
          body.append(
            el("div", {
              class: "gb-custom-summary",
              "data-elevated": String(Boolean(summary.elevated)),
              text: summaryText,
            }),
            el("div", {
              class: "gb-custom-summary",
              "data-elevated": "false",
              text: tr("overlay.readOnlyPolicyNotice"),
            })
          );
        } else {
          // 1. 默认摘要：审批 / 自动放行（完全放开）二选一
          const approveCard = el(
            "button",
            {
              type: "button",
              class: "gb-mode-card",
              role: "radio",
              "aria-checked": String(simpleMode === "approve"),
              disabled: saving,
            },
            [
              el("span", { class: "gb-mode-head" }, [
                el("span", { class: "gb-mode-title" }, [
                  el("span", { class: "gb-icon-badge", "data-tone": simpleMode === "approve" ? "cobalt" : "neutral" }, [
                    svgIcon("shield", 13),
                  ]),
                  tr("overlay.modeApproveTitle"),
                ]),
                simpleMode === "approve"
                  ? el("span", { class: "gb-chip", "data-tone": "cobalt", text: tr("overlay.enabledBadge") })
                  : null,
              ]),
              el("span", {
                class: "gb-mode-desc",
                text: tr("overlay.modeApproveDesc"),
              }),
            ]
          );
          approveCard.addEventListener("click", () => ctx.applyApproveMode());

          const autoCard = el(
            "button",
            {
              type: "button",
              class: "gb-mode-card",
              role: "radio",
              "aria-checked": String(simpleMode === "auto"),
              "data-auto": "true",
              disabled: saving,
            },
            [
              el("span", { class: "gb-mode-head" }, [
                el("span", { class: "gb-mode-title" }, [
                  el("span", { class: "gb-icon-badge", "data-tone": simpleMode === "auto" ? "auto" : "neutral" }, [
                    svgIcon("bolt", 13),
                  ]),
                  tr("overlay.modeAutoTitle"),
                ]),
                simpleMode === "auto"
                  ? el("span", { class: "gb-chip", "data-tone": "auto", text: tr("overlay.enabledBadge") })
                  : null,
              ]),
              el("span", {
                class: "gb-mode-desc",
                text: tr("overlay.modeAutoDesc"),
              }),
            ]
          );
          autoCard.addEventListener("click", () => {
            if (simpleMode === "auto" && state.skipWebConsent) return;
            state.riskConfirm = { kind: "auto_all", checked: false };
            ctx.renderTop();
          });

          body.append(
            el("div", { class: "gb-mode-grid", role: "radiogroup", "aria-label": tr("overlay.permModeAria") }, [
              approveCard,
              autoCard,
            ])
          );

          if (simpleMode === "custom") {
            const summaryText = summary.detail
              ? tr("overlay.activePolicyWithDetail", { label: summary.label, detail: summary.detail })
              : tr("overlay.activePolicy", { label: summary.label });
            body.append(
              el("div", {
                class: "gb-custom-summary",
                "data-elevated": String(Boolean(summary.elevated)),
                text: state.policyDirty ? `${summaryText}${tr("overlay.unsavedSuffix")}` : summaryText,
              })
            );
          }
        }

        // 2. 摘要区开关：允许单独开启/关闭「自动跳过网页权限确认」（开启时弹出完整风险确认框）
        const skipToggle = el("button", {
          type: "button",
          class: "gb-toggle-pill",
          role: "switch",
          "aria-checked": String(state.skipWebConsent),
          "aria-label": tr("overlay.skipWebLabel"),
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
          el("div", { class: "gb-switch-row", "data-on": String(state.skipWebConsent) }, [
            el("div", { class: "gb-switch-left" }, [
              el("span", { class: "gb-icon-badge", "data-tone": state.skipWebConsent ? "cobalt" : "neutral" }, [
                svgIcon("cloud", 13),
              ]),
              el("div", { class: "gb-switch-info" }, [
                el("div", { class: "gb-switch-title", text: tr("overlay.skipWebLabel") }),
              ]),
            ]),
            skipToggle,
          ])
        );

        if (state.policySaveState === "error") {
          const errRow = el(
            "div",
            { style: "display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;" },
            [el("span", { style: "font-size:12px;color:var(--danger);", text: state.policySaveMessage })]
          );
          if (state.policySaveCode === "revision_conflict") {
            const reloadBtn = el("button", { type: "button", class: "gb-btn-ghost", text: tr("overlay.reloadConfig") });
            reloadBtn.addEventListener("click", () => ctx.refreshAll(true, false));
            errRow.append(reloadBtn);
          }
          body.append(errRow);
        }

        // 3. 全部细粒度控制默认收起在「更多设置」
        const moreChev = svgIcon("chevRight", 12, "gb-chev");
        moreChev.setAttribute("data-open", String(state.moreSettingsOpen));
        const moreBtn = el(
          "button",
          {
            type: "button",
            class: "gb-more-toggle",
            "aria-expanded": String(state.moreSettingsOpen),
          },
          [
            moreChev,
            el("span", { text: state.moreSettingsOpen ? tr("overlay.hideMoreSettings") : tr("overlay.moreSettings") }),
          ]
        );
        moreBtn.addEventListener("click", () => {
          state.moreSettingsOpen = !state.moreSettingsOpen;
          ctx.renderTop();
        });
        body.append(moreBtn);

        if (state.moreSettingsOpen) {
          const adv = el("div", { class: "gb-advanced-wrap" });

          if (dash.connections.length > 1) {
            const connSel = el("select", { class: "gb-select", "aria-label": tr("overlay.connIdentityAria") });
            for (const c of dash.connections) {
              const opt = el("option", { value: c.id, text: c.label || c.id });
              if (c.id === state.selectedConnectionId) opt.selected = true;
              connSel.append(opt);
            }
            connSel.addEventListener("change", () => {
              state.selectedConnectionId = connSel.value;
              ctx.syncPolicySelection(true);
              ctx.renderAll();
            });
            adv.append(el("div", {}, [el("span", { class: "gb-select-wrap" }, [connSel])]));
          }

          const setField = (k, v) => {
            draft[k] = v;
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const setTask = (taskName, v) => {
            draft.tasks = { ...(draft.tasks ?? {}), [taskName]: v };
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const setPlugin = (permKey, v) => {
            draft.plugins = { ...(draft.plugins ?? {}), [permKey]: v };
            state.policyDirty = JSON.stringify(draft) !== state.policyBaseline;
            state.policySaveState = "idle";
            ctx.renderTop();
          };
          const makeRow = (name, sub, value, onPick, warn = false) =>
            el("div", { class: "gb-prow" }, [
              el("div", { class: "gb-prow-info" }, [
                el("div", { class: "gb-prow-name", text: name }),
                sub ? el("div", { class: warn ? "gb-prow-sub warn" : "gb-prow-sub", text: sub }) : null,
              ]),
              renderTri(value, saving, onPick),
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
            el("h4", { class: "gb-box-title", text: tr("overlay.finePermTitle", { path: project.path }) }),
            makeRow(tr("overlay.permRead"), tr("overlay.permReadDesc"), draft.read, (v) => setField("read", v)),
            makeRow(tr("overlay.permWrite"), tr("overlay.permWriteDesc"), draft.write, (v) => setField("write", v)),
          ];
          if (hasCommandCap) {
            leftRows.push(
              makeRow(
                tr("overlay.permCmd"),
                tr("overlay.permCmdDesc"),
                draft.command ?? "deny",
                (v) => setField("command", v),
                draft.command === "allow"
              )
            );
            const prefixes = sanitizeCommandPrefixes(draft.commandAllowPrefixes);
            if (prefixes.length > 0 && draft.command === "ask") {
              leftRows.push(
                el("div", { class: "gb-prefix-bar", "aria-label": tr("overlay.allowedPrefixesAria") }, [
                  el("span", { class: "gb-prefix-label", text: tr("overlay.allowedPrefixesLabel") }),
                  ...prefixes.map((prefix) => {
                    if (!policyEditable) {
                      return el("span", { class: "gb-prefix-chip" }, [el("span", { text: prefix })]);
                    }
                    const delBtn = el("button", {
                      type: "button",
                      class: "gb-prefix-del",
                      disabled: saving,
                      title: tr("overlay.revokePrefixTitle", { prefix }),
                      "aria-label": tr("overlay.revokePrefixTitle", { prefix }),
                      text: "×",
                    });
                    delBtn.addEventListener("click", () => removeCmdPrefix(prefix));
                    return el("span", { class: "gb-prefix-chip" }, [el("span", { text: prefix }), delBtn]);
                  }),
                ])
              );
            }
          }
          for (const t of project.tasks) {
            leftRows.push(makeRow(tr("overlay.taskRow", { name: t }), "", draft.tasks?.[t] ?? "deny", (v) => setTask(t, v)));
          }
          const leftBox = el("div", { class: "gb-box" }, leftRows);

          const rightBox = el("div", { class: "gb-box gb-box-danger" }, [
            el("h4", { class: "gb-box-title", text: tr("overlay.highRiskTitle") }),
            makeRow(tr("overlay.permDelete"), tr("overlay.permDeleteDesc"), draft.delete, (v) => setField("delete", v)),
            makeRow(tr("overlay.permPush"), tr("overlay.permPushDesc"), draft.push, (v) => setField("push", v)),
            makeRow(tr("overlay.permPower"), tr("overlay.permPowerDesc"), draft.power, (v) => setField("power", v), true),
          ]);

          adv.append(el("div", { class: "gb-perm-cols" }, [leftBox, rightBox]));

          // 仅当后端加载了可选插件（如 Godot 扩展包）时才动态渲染插件权限分组
          if (installedPlugins.length > 0) {
            const pluginBox = el("div", { class: "gb-box" }, [
              el("h4", { class: "gb-box-title", text: tr("overlay.pluginsTitle", { count: installedPlugins.length }) }),
              ...installedPlugins.map((pl) =>
                makeRow(
                  pl.name || pl.id,
                  pl.description || tr("overlay.pluginFallbackDesc", { key: pl.permissionKey }),
                  draft.plugins?.[pl.permissionKey] ?? "deny",
                  (v) => setPlugin(pl.permissionKey, v),
                  pl.risk === "high"
                )
              ),
            ]);
            adv.append(pluginBox);
          }

          if (policyEditable) {
            const footActions = el("div", { class: "gb-apr-actions" });
            if (state.policyDirty && !saving) {
              const resetBtn = el("button", { type: "button", class: "gb-btn-ghost", text: tr("overlay.reset") });
              resetBtn.addEventListener("click", () => {
                state.policyDraft = JSON.parse(state.policyBaseline);
                state.policyDirty = false;
                ctx.renderTop();
              });
              footActions.append(resetBtn);
            }
            const saveBtn = el("button", {
              type: "button",
              class: "gb-btn-primary",
              disabled: notInstalled || saving || !state.policyDirty,
              text: notInstalled ? tr("overlay.backendNotConnected") : saving ? tr("overlay.saving") : tr("overlay.saveFineSettings"),
            });
            saveBtn.addEventListener("click", () => ctx.savePolicyObject(state.policyDraft));
            footActions.append(saveBtn);

            adv.append(
              el("div", { class: "gb-perm-foot" }, [
                el("span", {
                  style: "font-size:11.5px;color:var(--ink-muted);",
                  text: notInstalled
                    ? tr("overlay.previewNotEnforced")
                    : state.policyDirty
                      ? tr("overlay.unsavedChanges")
                      : tr("overlay.policyVersion", { rev: state.policyRevision }),
                }),
                footActions,
              ])
            );
          }

          // Gemini 网页 @ 菜单挂载的目标连接名称（供「激活工具」按钮精准选中）
          const connInput = el("input", {
            type: "text",
            class: "gb-ws-input",
            value: state.connectorNameDraft,
            placeholder: tr("overlay.connNamePlaceholder", { name: ctx.defaultConnectorName }),
            "aria-label": tr("overlay.connNameAria"),
            "data-field": "connector-name",
          });
          connInput.addEventListener("input", () => {
            state.connectorNameDraft = connInput.value;
          });
          const saveConnectorName = () => {
            const next = normalizeConnectorName(connInput.value);
            ctx.setConnectorName(next);
            ctx.showToast(tr("overlay.connNameSaved", { name: ctx.effectiveConnectorName() }), "ok");
            ctx.renderAll();
          };
          connInput.addEventListener("keydown", (ev) => {
            if (ev.key === "Enter") {
              ev.preventDefault();
              saveConnectorName();
            }
          });
          const connSaveBtn = el("button", {
            type: "button",
            class: "gb-btn-ghost",
            "data-action": "save-connector-name",
            text: tr("overlay.save"),
          });
          connSaveBtn.addEventListener("click", saveConnectorName);

          const connectorBox = el("div", { class: "gb-box", "data-section": "connector-name" }, [
            el("h4", { class: "gb-box-title", text: tr("overlay.connNameBoxTitle") }),
            el("div", { class: "gb-connector-inline-form" }, [connInput, connSaveBtn]),
            el("div", {
              style: "font-size:11.5px;color:var(--ink-muted);margin-top:6px;line-height:1.45;",
              text: tr("overlay.connNameBoxHint", { name: ctx.defaultConnectorName }),
            }),
          ]);
          adv.append(connectorBox);

          // 界面语言切换（与侧边栏、桌面托盘和后端共享偏好）
          const langSel = el("select", {
            class: "gb-select",
            "aria-label": tr("lang.toggleAria"),
            "data-field": "ui-language",
          });
          const curLangPref = getLangPref();
          for (const opt of LANG_OPTIONS) {
            const label = opt.value === "auto" ? tr("lang.auto") : opt.label;
            const o = el("option", { value: opt.value, text: label });
            if (opt.value === curLangPref) o.selected = true;
            langSel.append(o);
          }
          langSel.addEventListener("change", () => {
            const next = langSel.value;
            setLangPref(next);
            if (dash?.capabilities?.uiLanguage === true && typeof transport.setLanguage === "function") {
              transport.setLanguage(next).catch(() => {});
            }
            const optObj = LANG_OPTIONS.find((x) => x.value === next);
            const label = !optObj || optObj.value === "auto" ? tr("lang.auto") : optObj.label;
            ctx.showToast(tr("lang.saved", { current: label }), "ok");
            ctx.renderAll();
          });
          const langBox = el("div", { class: "gb-box", "data-section": "ui-language" }, [
            el("h4", { class: "gb-box-title", text: tr("overlay.langBoxTitle") }),
            langSel,
            el("div", {
              style: "font-size:11.5px;color:var(--ink-muted);margin-top:6px;line-height:1.45;",
              text: tr("overlay.langBoxHint"),
            }),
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
        body.append(el("div", { class: "gb-empty", text: tr("overlay.recordsEmpty") }));
      } else {
        for (const a of state.activities) {
          const rawMeta = STATUS_META[a.status];
          const meta = rawMeta ? { label: tr(rawMeta.labelKey), tone: rawMeta.tone } : { label: a.status, tone: "neutral" };
          const row = el("div", { class: "gb-list-row" }, [
            el("div", { class: "gb-list-head" }, [
              el("strong", { text: formatAction(a.action, a.actionLabel) }),
              el("span", { class: "gb-chip", "data-tone": meta.tone, text: meta.label }),
            ]),
            el("div", {
              style: "font-size:11.5px;color:var(--ink-muted);margin-bottom:3px;",
              text: `${a.projectId || ""} · ${formatTime(a.createdAt)}`.replace(/^ · /, ""),
            }),
            el("div", { style: "font-size:12.5px;color:var(--ink-sec);", text: a.summary || "" }),
          ]);
          if (a.log) {
            const det = el("details", { class: "gb-log-details", open: state.expandedLogIds.has(a.id) }, [
              el("summary", { text: tr("overlay.recordsViewLog") }),
              el("pre", { class: "gb-log-pre", text: a.log }),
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
          const moreBtn = el("button", {
            type: "button",
            class: "gb-btn-ghost",
            disabled: state.loadingMoreActivity,
            text: state.loadingMoreActivity ? tr("overlay.recordsLoadingMore") : tr("overlay.recordsLoadMore"),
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
              ctx.showToast(err?.message || tr("overlay.recordsLoadFailed"), "error");
            } finally {
              state.loadingMoreActivity = false;
              ctx.renderTop();
            }
          });
          body.append(el("div", { style: "text-align:center;margin-top:4px;" }, [moreBtn]));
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
    renderDrawer,
  };
}

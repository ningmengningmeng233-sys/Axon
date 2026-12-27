// @ts-check
/// <reference path="./overlay.d.ts" />
// 默认关闭、独立故障隔离的可选增强模块：左侧项目文件夹分类栏 + 可选自动切换 Gemini 任务模式

import { getLang } from "../i18n.js";
import { el } from "../renderers.js";

export const ENHANCEMENTS_STORAGE_KEY = "axon_ext_enhancements_v1";
const CHAT_MAP_STORAGE_KEY = "axon_ext_project_chat_map_v1";
const OBSERVER_THROTTLE_MS = 650;
const MAX_AUTO_TASK_ATTEMPTS = 3;

// 绝对禁止模拟点击任何确认/授权/放行/提交/删除类按钮
const FORBIDDEN_AUTO_CLICK_RE =
  /允许|同意|确认|授权|批准|放行|删除|提交|发送|始终|覆盖|allow|approve|confirm|consent|authorize|grant|delete|submit|send|always/i;

const TASK_MODE_TRIGGER_RE = /^(?:模式|mode|工具|tools|常规|默认|快速|fast|pro|thinking|思考)$/i;
const TASK_MODE_OPTION_RE = /^(?:任务|task|tasks|代理|agent|agent mode|任务模式)$/i;

export const PROJECT_DOCK_CSS = `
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

/**
 * 规范化增强开关配置，两个选项严格默认关闭（false）。
 * @param {unknown} raw
 * @returns {ExtensionEnhancementsConfig}
 */
export function normalizeEnhancements(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return { projectDockEnabled: false, autoTaskModeEnabled: false };
  }
  const obj = /** @type {Record<string, unknown>} */ (raw);
  return {
    projectDockEnabled: obj.projectDockEnabled === true,
    autoTaskModeEnabled: obj.autoTaskModeEnabled === true,
  };
}

/**
 * 安全检查一个候选元素是否严禁被自动切换模式触碰。
 * @param {Element | null | undefined} node
 * @returns {boolean}
 */
export function isForbiddenAutoClickTarget(node) {
  if (!node) return true;
  if (node.closest?.("remy-confirmation-card-v2, remy-confirmation-card, [data-axon-host], [data-preview-consent-card]")) {
    return true;
  }
  const hint = [
    node.getAttribute?.("aria-label") || "",
    node.getAttribute?.("title") || "",
    node.getAttribute?.("data-action") || "",
    node.textContent || "",
  ]
    .join(" ")
    .trim();
  if (!hint) return true;
  return FORBIDDEN_AUTO_CLICK_RE.test(hint);
}

/**
 * 从页面只读读取历史对话链接（选择器失效时安全返回空数组）。
 * @param {Document} doc
 * @returns {Array<{ path: string, title: string }>}
 */
function scanGeminiHistoryLinks(doc) {
  if (!doc?.querySelectorAll) return [];
  /** @type {Array<{ path: string, title: string }>} */
  const found = [];
  const seen = new Set();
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

/**
 * 创建完全故障隔离的可选增强控制器（默认全关闭）。
 * @param {OverlayContext} ctx
 * @returns {ProjectDockController}
 */
export function createProjectDockController(ctx) {
  let destroyed = false;
  let faulted = false;
  let collapsed = false;
  /** @type {string | null} */
  let autoDisabledReason = null;

  /** @type {ExtensionEnhancementsConfig} */
  let config = { projectDockEnabled: false, autoTaskModeEnabled: false };
  /** @type {AbortController | null} */
  let activeAc = null;
  /** @type {MutationObserver | null} */
  let observer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let throttleTimer = null;
  /** @type {(() => void) | null} */
  let unsubStorage = null;
  /** @type {HTMLElement | null} */
  let dockLayer = null;

  /** @type {Record<string, string>} */
  let chatProjectMap = {};
  const attemptedAutoPaths = new Set();
  let autoAttempts = 0;

  function loadChatMap() {
    try {
      const raw = globalThis.localStorage?.getItem(CHAT_MAP_STORAGE_KEY);
      if (!raw) return;
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        /** @type {Record<string, string>} */
        const clean = {};
        for (const [k, v] of Object.entries(parsed)) {
          if (typeof k === "string" && k.startsWith("/") && typeof v === "string" && v.trim()) {
            clean[k] = v.trim();
          }
        }
        chatProjectMap = clean;
      }
    } catch {}
  }

  function saveChatMap() {
    try {
      globalThis.localStorage?.setItem(CHAT_MAP_STORAGE_KEY, JSON.stringify(chatProjectMap));
    } catch {}
  }

  function unbindRuntime() {
    if (throttleTimer) {
      clearTimeout(throttleTimer);
      throttleTimer = null;
    }
    if (observer) {
      try {
        observer.disconnect();
      } catch {}
      observer = null;
    }
    if (activeAc) {
      try {
        activeAc.abort();
      } catch {}
      activeAc = null;
    }
    if (dockLayer) {
      try {
        dockLayer.remove();
      } catch {}
      dockLayer = null;
    }
  }

  /** @param {string} reason */
  function disableSelfSilently(reason) {
    autoDisabledReason = reason;
    if (observer) {
      try {
        observer.disconnect();
      } catch {}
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

      // 优先检测是否已有任务模式菜单项可见（绝不触碰任何确认/授权按钮）
      for (const item of candidates) {
        const role = item.getAttribute?.("role") || "";
        if (role !== "menuitem" && role !== "option") continue;
        if (isForbiddenAutoClickTarget(item)) continue;
        const label = String(item.textContent ?? "").trim();
        if (TASK_MODE_OPTION_RE.test(label)) {
          attemptedAutoPaths.add(pathname);
          if (typeof /** @type {HTMLElement} */ (item).click === "function") {
            /** @type {HTMLElement} */ (item).click();
          }
          return;
        }
      }

      // 若页面未出现可识别的模式触发器，静默自停该子组件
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
        } catch {}
        dockLayer = null;
      }
      return;
    }

    try {
      if (!activeAc) activeAc = new AbortController();
      if (!dockLayer) {
        dockLayer = el("div", {
          class: "axon-pd-layer",
          "data-axon-project-dock": "1",
          "data-theme": ctx.state.theme,
        });
        ctx.topShadow.append(dockLayer);
      }

      const en = getLang() === "en";
      const rawWs = ctx.state.dashboard?.workspace;
      const projects = Array.isArray(ctx.state.dashboard?.projects) && ctx.state.dashboard.projects.length > 0
        ? ctx.state.dashboard.projects
        : rawWs && (rawWs.id || rawWs.name)
          ? [{ id: String(rawWs.id || rawWs.name), name: String(rawWs.name || rawWs.id), readOnly: Boolean(rawWs.readOnly) }]
          : [];
      const historyLinks = scanGeminiHistoryLinks(document);
      const curPath = globalThis.location?.pathname || "/";

      const dock = el("aside", {
        class: "axon-pd-dock",
        "data-collapsed": String(collapsed),
        "aria-label": en ? "Project Folders" : "项目文件夹栏",
      });

      const collapseBtn = el("button", {
        type: "button",
        class: "axon-pd-btn",
        "data-axon-pd-action": "toggle-collapse",
        text: collapsed ? (en ? "Open" : "展开") : (en ? "Hide" : "收起"),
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
        el("div", { class: "axon-pd-head" }, [
          el("span", { class: "axon-pd-title", text: en ? "Projects" : "项目栏" }),
          collapseBtn,
        ])
      );

      if (!collapsed) {
        const body = el("div", { class: "axon-pd-body" });
        if (projects.length === 0) {
          body.append(el("div", { class: "axon-pd-empty", text: en ? "No local workspaces" : "暂无本地工作区" }));
        } else {
          for (const proj of projects) {
            const projChats = historyLinks.filter((link) => chatProjectMap[link.path] === proj.id);
            const group = el("div", { class: "axon-pd-group", "data-project-id": proj.id });

            const assignBtn = el("button", {
              type: "button",
              class: "axon-pd-btn",
              "data-axon-pd-assign": proj.id,
              text: en ? "+Chat" : "+归类",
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
              el("div", { class: "axon-pd-group-head" }, [
                el("span", { text: proj.id }),
                assignBtn,
              ])
            );

            if (projChats.length > 0) {
              const ul = el("ul", { class: "axon-pd-chat-list" });
              for (const chat of projChats) {
                const btn = el("button", {
                  type: "button",
                  class: "axon-pd-chat-btn",
                  title: chat.title,
                  text: chat.title,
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
                ul.append(el("li", {}, [btn]));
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

  /** @param {ExtensionEnhancementsConfig} nextConfig */
  function applyConfig(nextConfig) {
    if (destroyed || faulted) return;
    const norm = normalizeEnhancements(nextConfig);
    config = norm;
    // 先彻底解绑旧监听与旧 Observer，杜绝 SPA / 切换产生重复监听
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
        Promise.resolve(ctx.transport.getEnhancements())
          .then((loaded) => {
            if (!destroyed && !faulted) applyConfig(normalizeEnhancements(loaded));
          })
          .catch(() => {});
      } else {
        const ext = globalThis.browser ?? globalThis.chrome;
        const area = ext?.storage?.local;
        if (area?.get) {
          if (globalThis.browser?.storage?.local?.get) {
            Promise.resolve(area.get(ENHANCEMENTS_STORAGE_KEY))
              .then((res) => {
                if (!destroyed && !faulted) {
                  applyConfig(normalizeEnhancements(res?.[ENHANCEMENTS_STORAGE_KEY]));
                }
              })
              .catch(() => {});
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
          /** @param {Record<string, { newValue?: unknown }>} changes @param {string} areaName */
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
            } catch {}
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
        observerActive: Boolean(observer),
      };
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      try {
        unsubStorage?.();
      } catch {}
      unsubStorage = null;
      unbindRuntime();
    },
  };
}

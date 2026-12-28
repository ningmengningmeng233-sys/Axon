// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 侧栏可选网页增强开关子模块（默认全部关闭，独立持久化于 axon_ext_enhancements_v1）

import { getLang } from "../i18n.js";
import { $ } from "./panel_helpers.js";

export const ENHANCEMENTS_STORAGE_KEY = "axon_ext_enhancements_v1";
export const ENHANCEMENTS_COLLAPSED_KEY = "axon_enhancements_collapsed";

function readEnhancementsCollapsed() {
  try {
    return globalThis.localStorage?.getItem(ENHANCEMENTS_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

function writeEnhancementsCollapsed(collapsed) {
  try {
    globalThis.localStorage?.setItem(ENHANCEMENTS_COLLAPSED_KEY, collapsed ? "1" : "0");
  } catch {}
}

export function normalizeEnhancementsConfig(raw) {
  return {
    projectDockEnabled: Boolean(raw && typeof raw === "object" && raw.projectDockEnabled === true),
    autoTaskModeEnabled: Boolean(raw && typeof raw === "object" && raw.autoTaskModeEnabled === true),
  };
}

export async function readEnhancementsConfig(ext = globalThis.browser ?? globalThis.chrome) {
  const area = ext?.storage?.local;
  if (area?.get) {
    try {
      if (globalThis.browser?.storage?.local?.get && area === globalThis.browser.storage.local) {
        const res = await area.get(ENHANCEMENTS_STORAGE_KEY);
        return normalizeEnhancementsConfig(res?.[ENHANCEMENTS_STORAGE_KEY]);
      }
      return await new Promise((resolve) => {
        try {
          area.get([ENHANCEMENTS_STORAGE_KEY], (res) => {
            if (globalThis.chrome?.runtime?.lastError) {
              resolve(normalizeEnhancementsConfig(null));
              return;
            }
            resolve(normalizeEnhancementsConfig(res?.[ENHANCEMENTS_STORAGE_KEY]));
          });
        } catch {
          resolve(normalizeEnhancementsConfig(null));
        }
      });
    } catch {
      return normalizeEnhancementsConfig(null);
    }
  }
  try {
    const raw = globalThis.localStorage?.getItem(ENHANCEMENTS_STORAGE_KEY);
    return normalizeEnhancementsConfig(raw ? JSON.parse(raw) : null);
  } catch {
    return normalizeEnhancementsConfig(null);
  }
}

export async function writeEnhancementsConfig(next, ext = globalThis.browser ?? globalThis.chrome) {
  const clean = normalizeEnhancementsConfig(next);
  const area = ext?.storage?.local;
  if (area?.set) {
    if (globalThis.browser?.storage?.local?.set && area === globalThis.browser.storage.local) {
      await area.set({ [ENHANCEMENTS_STORAGE_KEY]: clean });
      return clean;
    }
    await new Promise((resolve, reject) => {
      try {
        area.set({ [ENHANCEMENTS_STORAGE_KEY]: clean }, () => {
          const lastErr = globalThis.chrome?.runtime?.lastError;
          if (lastErr) reject(new Error(lastErr.message || String(lastErr)));
          else resolve();
        });
      } catch (err) {
        reject(err);
      }
    });
    return clean;
  }
  try {
    globalThis.localStorage?.setItem(ENHANCEMENTS_STORAGE_KEY, JSON.stringify(clean));
  } catch {}
  return clean;
}

export function createEnhancementsController({ state, showToast }) {
  let collapsed = readEnhancementsCollapsed();
  let busy = false;
  let mounted = false;

  function ensureCardDom() {
    if (mounted) return $("axon-enhancements-card");
    const anchor = $("plan-sync-card");
    if (!anchor || !anchor.parentElement) return null;

    const section = document.createElement("section");
    section.id = "axon-enhancements-card";
    section.className = "desktop-bar";
    section.dataset.collapsed = String(collapsed);

    const head = document.createElement("div");
    head.className = "desktop-collapse-head";

    const trigger = document.createElement("button");
    trigger.id = "axon-enhancements-collapse";
    trigger.className = "desktop-collapse-trigger";
    trigger.type = "button";
    trigger.setAttribute("aria-expanded", String(!collapsed));
    trigger.setAttribute("aria-controls", "axon-enhancements-body");

    const title = document.createElement("span");
    title.id = "axon-enhancements-title";
    title.className = "desktop-collapse-title";

    const summary = document.createElement("span");
    summary.id = "axon-enhancements-summary";
    summary.className = "desktop-collapse-summary";

    trigger.append(title, summary);

    const actions = document.createElement("div");
    actions.className = "desktop-collapse-actions";
    const collapseLabel = document.createElement("span");
    collapseLabel.id = "axon-enhancements-collapse-label";
    collapseLabel.className = "desktop-collapse-hint";
    actions.append(collapseLabel);
    head.append(trigger, actions);

    const body = document.createElement("div");
    body.id = "axon-enhancements-body";
    body.className = "desktop-bar-body";
    body.hidden = collapsed;

    const makeToggleRow = (inputId, labelId) => {
      const label = document.createElement("label");
      label.className = "desktop-check";
      const input = document.createElement("input");
      input.id = inputId;
      input.type = "checkbox";
      const text = document.createElement("span");
      text.id = labelId;
      label.append(input, text);
      return label;
    };

    body.append(
      makeToggleRow("axon-enh-project-dock", "axon-enh-project-dock-label"),
      makeToggleRow("axon-enh-auto-task", "axon-enh-auto-task-label")
    );

    section.append(head, body);
    anchor.insertAdjacentElement("afterend", section);
    mounted = true;

    const toggleCollapse = () => {
      collapsed = !collapsed;
      writeEnhancementsCollapsed(collapsed);
      renderEnhancementsCard();
    };
    trigger.addEventListener("click", toggleCollapse);
    collapseLabel.addEventListener("click", toggleCollapse);

    const bindSwitch = (inputId, key) => {
      $(inputId)?.addEventListener("change", async (event) => {
        if (busy) return;
        const checked = Boolean(event.target?.checked);
        const en = getLang() === "en";
        busy = true;
        renderEnhancementsCard();
        try {
          const next = {
            ...normalizeEnhancementsConfig(state.enhancementsConfig),
            [key]: checked,
          };
          state.enhancementsConfig = await writeEnhancementsConfig(next);
          showToast(en ? "Extension enhancement setting saved" : "网页增强开关已更新");
        } catch (err) {
          showToast(err?.message || (en ? "Failed to save setting" : "保存增强开关失败"), "error");
        } finally {
          busy = false;
          renderEnhancementsCard();
        }
      });
    };
    bindSwitch("axon-enh-project-dock", "projectDockEnabled");
    bindSwitch("axon-enh-auto-task", "autoTaskModeEnabled");

    return section;
  }

  function renderEnhancementsCard() {
    const card = ensureCardDom();
    if (!card) return;
    const en = getLang() === "en";
    const cfg = normalizeEnhancementsConfig(state.enhancementsConfig);
    const activeCount = (cfg.projectDockEnabled ? 1 : 0) + (cfg.autoTaskModeEnabled ? 1 : 0);

    card.dataset.collapsed = String(collapsed);
    const body = $("axon-enhancements-body");
    if (body) body.hidden = collapsed;
    const trigger = $("axon-enhancements-collapse");
    if (trigger) trigger.setAttribute("aria-expanded", String(!collapsed));

    const titleEl = $("axon-enhancements-title");
    if (titleEl) titleEl.textContent = en ? "Gemini Page Enhancements" : "Gemini 网页可选增强";
    const summaryEl = $("axon-enhancements-summary");
    if (summaryEl) {
      summaryEl.dataset.state = activeCount > 0 ? "running" : "stopped";
      summaryEl.textContent =
        activeCount > 0
          ? (en ? `${activeCount} on` : `已开 ${activeCount} 项`)
          : (en ? "Off by default" : "默认关闭");
    }
    const collapseLabel = $("axon-enhancements-collapse-label");
    if (collapseLabel) collapseLabel.textContent = collapsed ? (en ? "Expand" : "展开") : (en ? "Collapse" : "收起");

    const dockInput = $("axon-enh-project-dock");
    if (dockInput) {
      dockInput.checked = cfg.projectDockEnabled;
      dockInput.disabled = busy;
    }
    const dockLabel = $("axon-enh-project-dock-label");
    if (dockLabel) {
      dockLabel.textContent = en
        ? "Left collapsible project folder dock (default off, fault-isolated)"
        : "左侧可折叠项目文件夹分类栏（默认关闭，故障隔离）";
    }

    const taskInput = $("axon-enh-auto-task");
    if (taskInput) {
      taskInput.checked = cfg.autoTaskModeEnabled;
      taskInput.disabled = busy;
    }
    const taskLabel = $("axon-enh-auto-task-label");
    if (taskLabel) {
      taskLabel.textContent = en
        ? "Auto-switch Gemini task mode (default off, never clicks approvals)"
        : "自动切换 Gemini 任务模式（默认关闭，绝不触碰确认按钮）";
    }
  }

  async function refreshEnhancementsConfig() {
    state.enhancementsConfig = await readEnhancementsConfig();
    renderEnhancementsCard();
  }

  function setupEnhancementsControls() {
    collapsed = readEnhancementsCollapsed();
    renderEnhancementsCard();
    refreshEnhancementsConfig().catch(() => null);
  }

  return {
    renderEnhancementsCard,
    refreshEnhancementsConfig,
    setupEnhancementsControls,
  };
}

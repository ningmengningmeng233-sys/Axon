// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 侧栏通用 DOM、权限策略规范化与单站宿主权限辅助模块

import { IS_LIVE } from "../client.js";
import { getLang, t } from "../i18n.js";

export const $ = (id) => document.getElementById(id);

export function formatSyncClock(ts) {
  if (!Number.isFinite(ts)) return "";
  try {
    return new Intl.DateTimeFormat(getLang(), {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: false,
    }).format(new Date(ts));
  } catch {
    return "";
  }
}

export function sanitizeCommandPrefixes(list) {
  if (!Array.isArray(list)) return [];
  const seen = new Set();
  const out = [];
  for (const item of list) {
    if (typeof item !== "string") continue;
    const cleaned = item.trim();
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
  }
  return out;
}

export function supportsCommandPolicy(dash, raw = null) {
  return Boolean(
    dash?.capabilities?.command ||
      (raw && typeof raw === "object" && Object.prototype.hasOwnProperty.call(raw, "command"))
  );
}

export function defaultPolicy(connectionId, project, installedPlugins = [], withCommand = false) {
  const tasks = {};
  for (const name of project?.tasks ?? []) {
    tasks[name] = "deny";
  }
  const plugins = {};
  for (const pl of installedPlugins) {
    if (pl?.permissionKey) plugins[pl.permissionKey] = "deny";
  }
  const base = {
    connectionId,
    read: "deny",
    write: "deny",
    delete: "deny",
    push: "deny",
    power: "deny",
    tasks,
    plugins,
  };
  if (withCommand) {
    base.command = "deny";
    base.commandAllowPrefixes = [];
  }
  return base;
}

export function normalizePolicy(raw, connectionId, project, installedPlugins = [], withCommand = false) {
  const includeCommand = withCommand || Boolean(raw && Object.prototype.hasOwnProperty.call(raw, "command"));
  const base = defaultPolicy(connectionId, project, installedPlugins, includeCommand);
  if (!raw) return base;
  const pick = (v) => (v === "allow" || v === "ask" || v === "deny" ? v : "deny");
  const allowedTasks = new Set(project?.tasks ?? []);
  const tasks = { ...base.tasks };
  if (raw.tasks && typeof raw.tasks === "object") {
    for (const [k, v] of Object.entries(raw.tasks)) {
      if (allowedTasks.has(k)) tasks[k] = pick(v);
    }
  }
  const allowedPlugins = new Set(installedPlugins.map((pl) => pl?.permissionKey).filter(Boolean));
  const plugins = { ...base.plugins };
  if (raw.plugins && typeof raw.plugins === "object") {
    for (const [k, v] of Object.entries(raw.plugins)) {
      if (allowedPlugins.has(k)) plugins[k] = pick(v);
    }
  }
  const normalized = {
    connectionId: raw.connectionId || connectionId,
    read: pick(raw.read),
    write: pick(raw.write),
    delete: pick(raw.delete),
    push: pick(raw.push),
    power: pick(raw.power),
    tasks,
    plugins,
  };
  if (includeCommand) {
    normalized.command = pick(raw.command);
    normalized.commandAllowPrefixes = sanitizeCommandPrefixes(raw.commandAllowPrefixes);
  }
  return normalized;
}

export function focusCheckedRadio(key) {
  const labelMap = {
    read: t("perm.readName"),
    write: t("perm.writeName"),
    command: t("perm.cmdName"),
    delete: t("perm.deleteName"),
    push: t("perm.pushName"),
    power: t("perm.powerName"),
  };
  const aria = t("tri.aria", { label: labelMap[key] ?? key });
  const group = document.querySelector(`[role="radiogroup"][aria-label="${CSS.escape(aria)}"]`);
  const checked = group?.querySelector('[role="radio"][aria-checked="true"]');
  checked?.focus();
}

export async function hasSingleOriginPermission(originPattern) {
  const ext = globalThis.browser ?? globalThis.chrome;
  const perms = ext?.permissions;
  if (!perms?.contains) return false;
  try {
    if (globalThis.browser?.permissions?.contains) {
      return Boolean(await globalThis.browser.permissions.contains({ origins: [originPattern] }));
    }
    return await new Promise((resolve) => {
      try {
        globalThis.chrome.permissions.contains({ origins: [originPattern] }, (granted) => {
          resolve(Boolean(!globalThis.chrome?.runtime?.lastError && granted));
        });
      } catch {
        resolve(false);
      }
    });
  } catch {
    return false;
  }
}

export async function requestSingleOriginPermission(originPattern) {
  const ext = globalThis.browser ?? globalThis.chrome;
  const perms = ext?.permissions;
  if (!perms?.request) return false;
  if (globalThis.browser?.permissions?.request) {
    return Boolean(await globalThis.browser.permissions.request({ origins: [originPattern] }));
  }
  return new Promise((resolve, reject) => {
    try {
      globalThis.chrome.permissions.request({ origins: [originPattern] }, (granted) => {
        const lastErr = globalThis.chrome?.runtime?.lastError;
        if (lastErr) reject(new Error(lastErr.message || String(lastErr)));
        else resolve(Boolean(granted));
      });
    } catch (err) {
      reject(err);
    }
  });
}

export async function removeSingleOriginPermission(originPattern) {
  const ext = globalThis.browser ?? globalThis.chrome;
  const perms = ext?.permissions;
  if (!perms?.remove) return false;
  try {
    if (globalThis.browser?.permissions?.remove) {
      return Boolean(await globalThis.browser.permissions.remove({ origins: [originPattern] }));
    }
    return await new Promise((resolve) => {
      try {
        globalThis.chrome.permissions.remove({ origins: [originPattern] }, (removed) => {
          resolve(Boolean(!globalThis.chrome?.runtime?.lastError && removed));
        });
      } catch {
        resolve(false);
      }
    });
  } catch {
    return false;
  }
}

export function isSharedRequiredOriginPattern(originPattern) {
  const cleaned = String(originPattern ?? "").replace(/\/\*$/, "");
  if (!cleaned) return false;
  try {
    const host = new URL(cleaned).hostname.toLowerCase();
    return host === "gemini.google.com" || host === "google.com" || host.endsWith(".google.com");
  } catch {
    return false;
  }
}

export async function removeSingleOriginPermissionWithVerify(originPattern) {
  if (!IS_LIVE || !originPattern) {
    return { attempted: false, apiReturned: false, stillGranted: false, revoked: true, state: "not_applicable" };
  }
  if (isSharedRequiredOriginPattern(originPattern)) {
    return { attempted: false, apiReturned: false, stillGranted: true, revoked: false, state: "shared" };
  }
  const apiReturned = await removeSingleOriginPermission(originPattern);
  const stillGranted = await hasSingleOriginPermission(originPattern);
  if (!stillGranted) {
    return { attempted: true, apiReturned, stillGranted: false, revoked: true, state: "removed" };
  }
  return {
    attempted: true,
    apiReturned,
    stillGranted: true,
    revoked: false,
    state: apiReturned ? "remove_failed" : "retained",
  };
}

export function formatUnbindPermissionToast(label, permResult, schedulePending, en) {
  const timerNote = schedulePending
    ? (en ? " (timer update pending)" : "（定时任务状态待确认）")
    : "";
  if (!IS_LIVE || permResult.state === "not_applicable") {
    return en
      ? `Stopped syncing ${label}${timerNote}`
      : `已停采「${label}」${timerNote}`;
  }
  if (permResult.state === "removed") {
    return en
      ? `Stopped syncing ${label} and revoked site permission${timerNote}`
      : `已停采「${label}」并已撤销站点权限${timerNote}`;
  }
  if (permResult.state === "shared") {
    return en
      ? `Stopped syncing ${label} (shared browser permission kept)${timerNote}`
      : `已停采「${label}」（该站点权限与其他功能共用，已保留）${timerNote}`;
  }
  return en
    ? `Stopped syncing ${label} (site permission still retained or revoke failed)${timerNote}`
    : `已停采「${label}」（站点权限仍保留或撤权失败）${timerNote}`;
}

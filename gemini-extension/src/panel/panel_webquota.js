// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 侧栏 Gemini 额度中继同步卡片子模块

import { getWebQuotaSyncState, setWebQuotaSyncConfig, syncWebQuotaNow } from "../client.js";
import { getLang } from "../i18n.js";
import { $, formatSyncClock } from "./panel_helpers.js";

export function createWebQuotaController({ state, showToast }) {
  function renderWebQuotaSyncCard() {
    const card = $("webquota-sync-card");
    if (!card) return;
    const en = getLang() === "en";
    const st = state.webquotaSyncState ?? { enabled: false, accounts: [0] };
    const enabled = Boolean(st.enabled);
    const busy = Boolean(state.webquotaSyncBusy || st.syncing);
    const accounts = Array.isArray(st.accounts) && st.accounts.length > 0 ? st.accounts : [0];
    const collapsed = Boolean(state.webquotaSyncCollapsed);

    card.dataset.collapsed = String(collapsed);
    const bodyEl = $("webquota-sync-body");
    if (bodyEl) bodyEl.hidden = collapsed;
    const collapseBtn = $("webquota-sync-collapse");
    if (collapseBtn) collapseBtn.setAttribute("aria-expanded", String(!collapsed));
    const collapseLabel = $("webquota-sync-collapse-label");
    if (collapseLabel) collapseLabel.textContent = collapsed ? (en ? "Expand" : "展开") : (en ? "Collapse" : "收起");

    const titleEl = $("webquota-sync-title");
    if (titleEl) titleEl.textContent = en ? "Gemini Quota Relay" : "Gemini 额度中继";
    const toggleLabelEl = $("webquota-sync-toggle-label");
    if (toggleLabelEl) {
      toggleLabelEl.textContent = en
        ? "Enable Gemini Quota Relay Sync (off by default; syncs to Axon desktop only)"
        : "开启 Gemini 额度中继同步（默认关闭，仅同步至智枢桌面端）";
    }
    const accountsLabelEl = $("webquota-accounts-label");
    if (accountsLabelEl) accountsLabelEl.textContent = en ? "Authuser indices:" : "账号序号：";
    const authInput = $("webquota-authuser-input");
    if (authInput) {
      authInput.placeholder = en ? "Extra authuser (e.g. 1, 2)" : "添加额外账号序号（如 1、2）";
      authInput.disabled = busy;
    }
    const addBtn = $("webquota-authuser-add");
    if (addBtn) {
      addBtn.textContent = en ? "Add" : "添加";
      addBtn.disabled = busy;
    }

    const toggleEl = $("webquota-sync-toggle");
    if (toggleEl) {
      toggleEl.checked = enabled;
      toggleEl.disabled = busy;
    }
    const detailsEl = $("webquota-sync-details");
    if (detailsEl) {
      detailsEl.hidden = !enabled;
    }

    const quickBtn = $("webquota-sync-quick");
    const syncNowBtn = $("webquota-sync-now");
    if (quickBtn) {
      quickBtn.hidden = !collapsed || !enabled;
      quickBtn.disabled = busy;
      quickBtn.textContent = busy ? (en ? "Syncing..." : "同步中…") : (en ? "Sync now" : "立即同步");
    }
    if (syncNowBtn) {
      syncNowBtn.disabled = busy || !enabled;
      syncNowBtn.textContent = busy ? (en ? "Syncing..." : "同步中…") : (en ? "Sync now" : "立即同步");
    }

    const summaryEl = $("webquota-sync-summary");
    if (summaryEl) {
      if (!enabled) {
        summaryEl.dataset.state = "stopped";
        summaryEl.textContent = en ? "Off" : "已关闭";
      } else if (busy) {
        summaryEl.dataset.state = "starting";
        summaryEl.textContent = en ? "Syncing..." : "同步中…";
      } else if (st.ok === true) {
        summaryEl.dataset.state = "running";
        summaryEl.textContent = en ? "Synced" : "已同步";
      } else if (st.ok === false) {
        summaryEl.dataset.state = "error";
        summaryEl.textContent = en ? "Sync failed" : "同步异常";
      } else {
        summaryEl.dataset.state = "stopped";
        summaryEl.textContent = en ? "Enabled" : "已开启";
      }
    }

    const listEl = $("webquota-accounts-list");
    if (listEl) {
      listEl.replaceChildren();
      for (const idx of accounts) {
        const chip = document.createElement("span");
        chip.className = "prefix-chip";
        const textSpan = document.createElement("span");
        textSpan.textContent = idx === 0 ? (en ? "0 (default)" : "0（默认）") : String(idx);
        chip.append(textSpan);
        if (idx !== 0 || accounts.length > 1) {
          const delBtn = document.createElement("button");
          delBtn.type = "button";
          delBtn.className = "prefix-del";
          delBtn.disabled = busy;
          delBtn.textContent = "×";
          delBtn.setAttribute("aria-label", en ? `Remove authuser ${idx}` : `移除账号序号 ${idx}`);
          delBtn.addEventListener("click", async () => {
            if (state.webquotaSyncBusy) return;
            const remaining = accounts.filter((a) => a !== idx);
            state.webquotaSyncBusy = true;
            renderWebQuotaSyncCard();
            try {
              state.webquotaSyncState = await setWebQuotaSyncConfig({
                accounts: remaining.length > 0 ? remaining : [0],
              });
            } catch (err) {
              showToast(err?.message || (en ? "Failed to update accounts" : "更新账号序号失败"), "error");
            } finally {
              state.webquotaSyncBusy = false;
              renderWebQuotaSyncCard();
            }
          });
          chip.append(delBtn);
        }
        listEl.append(chip);
      }
    }

    const statusEl = $("webquota-sync-status");
    if (statusEl) {
      if (!enabled) {
        statusEl.textContent = en ? "Sync is turned off" : "同步已关闭";
      } else if (busy) {
        statusEl.textContent = en ? "Syncing session status..." : "正在同步登录状态…";
      } else if (st.lastSyncAt) {
        const clock = formatSyncClock(st.lastSyncAt);
        const okCount = Array.isArray(st.items) ? st.items.filter((i) => i.ok).length : 0;
        if (st.ok) {
          statusEl.textContent = en
            ? `Last synced at ${clock} · ${okCount} account(s)`
            : `上次同步 ${clock} · 成功 ${okCount}/${accounts.length} 个账号`;
        } else {
          statusEl.textContent = en ? `Last attempt at ${clock} failed` : `上次同步（${clock}）未成功`;
        }
      } else {
        statusEl.textContent = en ? "Not synced yet (10 min interval)" : "尚未同步（开启后每 10 分钟自动同步）";
      }
    }

    const hintEl = $("webquota-sync-hint");
    if (hintEl) {
      const hintText = st.error || st.warning || "";
      if (enabled && hintText) {
        hintEl.hidden = false;
        hintEl.textContent = hintText;
      } else {
        hintEl.hidden = true;
        hintEl.textContent = "";
      }
    }
  }

  async function refreshWebQuotaSyncState() {
    try {
      state.webquotaSyncState = await getWebQuotaSyncState();
    } catch {
      // Keep existing state if background is unreachable during transient wakeup
    }
    renderWebQuotaSyncCard();
  }

  function setupWebQuotaControls() {
    try {
      state.webquotaSyncCollapsed = localStorage.getItem("axon_webquota_sync_collapsed") === "1";
    } catch {}

    const toggleSyncCardCollapse = () => {
      state.webquotaSyncCollapsed = !state.webquotaSyncCollapsed;
      try {
        localStorage.setItem("axon_webquota_sync_collapsed", state.webquotaSyncCollapsed ? "1" : "0");
      } catch {}
      renderWebQuotaSyncCard();
    };
    $("webquota-sync-collapse")?.addEventListener("click", toggleSyncCardCollapse);
    $("webquota-sync-collapse-label")?.addEventListener("click", toggleSyncCardCollapse);

    const runManualWebQuotaSync = async () => {
      if (state.webquotaSyncBusy) return;
      const en = getLang() === "en";
      state.webquotaSyncBusy = true;
      renderWebQuotaSyncCard();
      try {
        state.webquotaSyncState = await syncWebQuotaNow();
        if (state.webquotaSyncState?.ok) {
          showToast(en ? "Web quota session synced" : "网页额度登录状态已同步");
        } else if (state.webquotaSyncState?.error) {
          showToast(state.webquotaSyncState.error, "error");
        }
      } catch (err) {
        showToast(err?.message || (en ? "Sync failed" : "同步失败"), "error");
      } finally {
        state.webquotaSyncBusy = false;
        renderWebQuotaSyncCard();
      }
    };

    $("webquota-sync-toggle")?.addEventListener("change", async (event) => {
      const enabled = Boolean(event.target?.checked);
      const en = getLang() === "en";
      if (state.webquotaSyncBusy) return;
      state.webquotaSyncBusy = true;
      renderWebQuotaSyncCard();
      try {
        state.webquotaSyncState = await setWebQuotaSyncConfig({ enabled });
        if (enabled) {
          state.webquotaSyncState = await syncWebQuotaNow();
          if (state.webquotaSyncState?.ok) {
            showToast(en ? "Gemini quota relay sync enabled and synced" : "已开启 Gemini 额度中继并完成首次同步");
          }
        } else {
          showToast(en ? "Gemini quota relay sync disabled" : "已关闭 Gemini 额度中继同步");
        }
      } catch (err) {
        showToast(err?.message || (en ? "Failed to update sync setting" : "更新同步开关失败"), "error");
      } finally {
        state.webquotaSyncBusy = false;
        renderWebQuotaSyncCard();
      }
    });

    $("webquota-account-form")?.addEventListener("submit", async (event) => {
      event.preventDefault();
      if (state.webquotaSyncBusy) return;
      const en = getLang() === "en";
      const input = $("webquota-authuser-input");
      const rawVal = String(input?.value ?? "").trim();
      const parsed = Number.parseInt(rawVal, 10);
      if (!Number.isInteger(parsed) || parsed < 0 || parsed > 99) {
        showToast(en ? "Enter an integer index between 0 and 99" : "请输入 0–99 的整数账号序号", "error");
        return;
      }
      const existing = Array.isArray(state.webquotaSyncState?.accounts) ? state.webquotaSyncState.accounts : [0];
      if (existing.includes(parsed)) {
        if (input) input.value = "";
        return;
      }
      state.webquotaSyncBusy = true;
      renderWebQuotaSyncCard();
      try {
        state.webquotaSyncState = await setWebQuotaSyncConfig({ accounts: [...existing, parsed] });
        if (input) input.value = "";
      } catch (err) {
        showToast(err?.message || (en ? "Failed to add account" : "添加账号序号失败"), "error");
      } finally {
        state.webquotaSyncBusy = false;
        renderWebQuotaSyncCard();
      }
    });

    $("webquota-sync-now")?.addEventListener("click", runManualWebQuotaSync);
    $("webquota-sync-quick")?.addEventListener("click", (event) => {
      event.stopPropagation();
      runManualWebQuotaSync();
    });
  }

  return {
    renderWebQuotaSyncCard,
    refreshWebQuotaSyncState,
    setupWebQuotaControls,
  };
}

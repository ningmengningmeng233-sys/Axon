// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (Axon)
// 侧栏全站套餐同步与绑定站点管理子模块（严守单串行写队列、预览优先绑定与损坏修复契约）

import {
  IS_LIVE,
  applyBoundPlanSitesRepair,
  bindPlanSite,
  getActiveTabForPlanBind,
  listBoundPlanSites,
  previewBoundPlanSitesRepair,
  previewPlanQuotaForTab,
  pushBoundPlanSitePayload,
  syncActiveTabPlanQuota,
  syncBoundPlanSite,
  unbindPlanSite,
} from "../client.js";
import { getLang } from "../i18n.js";
import {
  $,
  formatSyncClock,
  formatUnbindPermissionToast,
  hasSingleOriginPermission,
  removeSingleOriginPermissionWithVerify,
  requestSingleOriginPermission,
} from "./panel_helpers.js";

export function createPlanRadarController({ state, showToast }) {
  async function prewarmActiveTabForPlanBind() {
    try {
      const tabInfo = await getActiveTabForPlanBind();
      const hasPermission = IS_LIVE ? await hasSingleOriginPermission(tabInfo.originPattern) : true;
      state.planBindPrewarm = {
        tabInfo,
        hasPermission,
        updatedAt: Date.now(),
      };
    } catch {
      state.planBindPrewarm = {
        tabInfo: null,
        hasPermission: null,
        updatedAt: Date.now(),
      };
    }
    const bindBtnEl = $("plan-bind-site");
    if (bindBtnEl) {
      const host = state.planBindPrewarm?.tabInfo?.host;
      const en = getLang() === "en";
      bindBtnEl.title = host
        ? (en ? `Auto-sync ${host}` : `自动同步当前站点：${host}`)
        : (en ? "Bind active console site for 5-min auto-sync" : "绑定当前控制台站点，每 5 分钟自动静默同步");
    }
  }

  function renderPlanSyncCard() {
    const card = $("plan-sync-card");
    if (!card) return;
    const en = getLang() === "en";
    const ps = state.planSyncState;
    const isLoading = ps.status === "loading";
    const bindBusy = Boolean(state.planBindBusy);
    const boundSites = Array.isArray(state.planBoundSites) ? state.planBoundSites : [];

    const titleEl = $("plan-sync-title");
    if (titleEl) titleEl.textContent = en ? "Site Plan Sync" : "全站套餐同步";

    const btnEl = $("plan-sync-now");
    if (btnEl) {
      btnEl.disabled = isLoading || bindBusy;
      btnEl.textContent = isLoading ? (en ? "Syncing…" : "同步中…") : (en ? "Sync Page" : "同步当前页");
    }

    const bindBtnEl = $("plan-bind-site");
    if (bindBtnEl) {
      bindBtnEl.disabled = isLoading || bindBusy;
      bindBtnEl.textContent = bindBusy ? (en ? "Binding…" : "绑定中…") : (en ? "Auto-Sync Site" : "自动同步此站");
    }

    const badgeEl = $("plan-sync-badge");
    if (badgeEl) {
      if (isLoading || bindBusy) {
        badgeEl.dataset.state = "starting";
        badgeEl.textContent = en ? "Syncing…" : "同步中…";
      } else if (ps.status === "success") {
        badgeEl.dataset.state = "running";
        badgeEl.textContent = en ? "Synced" : "已同步";
      } else if (ps.status === "error") {
        badgeEl.dataset.state = "error";
        badgeEl.textContent = en ? "Failed" : "同步失败";
      } else if (boundSites.length > 0) {
        badgeEl.dataset.state = "running";
        badgeEl.textContent = en ? `${boundSites.length} bound` : `已绑 ${boundSites.length} 站`;
      } else {
        badgeEl.dataset.state = "stopped";
        badgeEl.textContent = en ? "Ready" : "待同步";
      }
    }

    const resultEl = $("plan-sync-result");
    if (resultEl) {
      resultEl.dataset.state = ps.status;
      if (isLoading) {
        resultEl.textContent = en
          ? "Reading active tab quota and pushing to Axon…"
          : "正在读取当前页套餐额度并安全推送到智枢…";
      } else if (ps.status === "success") {
        const clock = ps.updatedAt ? formatSyncClock(ps.updatedAt) : "";
        const prefix = clock ? `[${clock}] ` : "";
        resultEl.textContent = `${prefix}${ps.summary}`;
      } else if (ps.status === "error") {
        resultEl.textContent = ps.error || (en ? "Failed to sync active tab quota." : "同步当前页套餐额度失败");
      } else {
        resultEl.textContent = en
          ? "Supports New-API, One-API, Sub2API, OpenDesign, SiliconFlow, Bailian, Ark (zero cookies stored)."
          : "支持 New-API / One-API / Sub2API / OpenDesign / 硅基流动 / 百炼 / 火山方舟（零 Cookie 落盘）";
      }
    }

    const boundSection = $("plan-bound-section");
    const boundTitle = $("plan-bound-title");
    const boundCount = $("plan-bound-count");
    const boundStateEl = $("plan-bound-state");
    const boundList = $("plan-bound-list");
    if (boundTitle) {
      boundTitle.textContent = en ? "Bound Auto-Sync Sites (5 min)" : "已绑定自动同步站点（每 5 分钟）";
    }
    if (boundCount) {
      boundCount.textContent = `${boundSites.length}/16`;
    }
    if (boundSection && boundList) {
      boundSection.hidden = false;
      const boundStatus = state.planBoundStatus || "ready";
      if (boundStateEl) {
        boundStateEl.replaceChildren();
        boundStateEl.removeAttribute("data-tone");
        if (boundStatus === "loading" && boundSites.length === 0) {
          boundStateEl.hidden = false;
          boundStateEl.textContent = en ? "Loading bound sites…" : "正在加载已绑定自动同步站点…";
        } else if (boundStatus === "corrupted") {
          boundStateEl.hidden = false;
          boundStateEl.dataset.tone = "error";
          const preview = state.planBoundRepairPreview;
          const repairBusy = Boolean(state.planBoundRepairBusy);
          const box = document.createElement("div");
          box.className = "plan-bound-repair-box";

          const titleLine = document.createElement("div");
          titleLine.className = "plan-bound-repair-title";
          if (preview) {
            const validCount = Array.isArray(preview.validSites) ? preview.validSites.length : 0;
            const droppedCount = Number(preview.droppedCount) || 0;
            const dupCount = Number(preview.duplicateCount) || 0;
            titleLine.textContent = en
              ? `Bound site store corrupted (auto-sync paused). Recoverable: ${validCount}, invalid: ${droppedCount}, duplicate: ${dupCount}.`
              : `检测到绑定记录损坏（已暂停自动采集）：可保留 ${validCount} 条有效站点，异常 ${droppedCount} 条，重复 ${dupCount} 条。`;
          } else {
            titleLine.textContent =
              state.planBoundError ||
              (en
                ? "Bound site store is corrupted. Auto-sync is paused."
                : "站点绑定记录已损坏，已暂停自动采集，请先修复。");
          }
          box.append(titleLine);

          if (preview && Array.isArray(preview.validSites) && preview.validSites.length > 0) {
            const previewList = document.createElement("div");
            previewList.className = "plan-bound-repair-list";
            const labels = preview.validSites.map((s) => s.label || s.origin).join("、");
            previewList.textContent = en ? `Valid sites: ${labels}` : `可保留有效站点：${labels}`;
            box.append(previewList);
          }

          const btnRow = document.createElement("div");
          btnRow.className = "plan-bound-repair-actions";

          const runRepair = async (mode) => {
            if (state.planBoundRepairBusy) return;
            const ver = state.planBoundRepairPreview?.version;
            if (!ver) {
              await refreshBoundPlanSites(true);
              return;
            }
            state.planBoundRepairBusy = true;
            renderPlanSyncCard();
            try {
              const resp = await applyBoundPlanSitesRepair({ version: ver, mode });
              state.planBoundSites = Array.isArray(resp?.sites) ? resp.sites : [];
              state.planBoundStatus = "ready";
              state.planBoundError = "";
              state.planBoundRepairPreview = null;
              state.planBoundResetConfirm = false;
              const timerNote = resp?.schedulePending
                ? (en ? " Timer update pending." : "（定时任务待恢复）")
                : "";
              showToast(
                mode === "reset_all"
                  ? (en ? `Bound site list reset.${timerNote}` : `已清空并重置绑定站点列表${timerNote}`)
                  : (en
                      ? `Repaired bound sites (${state.planBoundSites.length} kept).${timerNote}`
                      : `已保留 ${state.planBoundSites.length} 个有效站点并完成修复${timerNote}`)
              );
            } catch (err) {
              if (err?.code === "repair_stale") {
                state.planBoundResetConfirm = false;
                try {
                  state.planBoundRepairPreview = await previewBoundPlanSitesRepair();
                } catch {}
                showToast(
                  en
                    ? "Store changed during preview. Preview refreshed; please confirm again."
                    : "绑定记录已变化，已刷新修复预览，请重新确认",
                  "error"
                );
              } else {
                showToast(err?.message || (en ? "Repair failed" : "修复失败"), "error");
              }
            } finally {
              state.planBoundRepairBusy = false;
              renderPlanSyncCard();
            }
          };

          const keepBtn = document.createElement("button");
          keepBtn.type = "button";
          keepBtn.className = "plan-bound-mini-btn";
          keepBtn.disabled = repairBusy || !preview;
          keepBtn.textContent = repairBusy ? "…" : (en ? "Keep Valid & Repair" : "保留有效项修复");
          keepBtn.addEventListener("click", () => runRepair("keep_valid"));
          btnRow.append(keepBtn);

          if (!state.planBoundResetConfirm) {
            const resetBtn = document.createElement("button");
            resetBtn.type = "button";
            resetBtn.className = "plan-bound-mini-btn danger";
            resetBtn.disabled = repairBusy || !preview;
            resetBtn.textContent = en ? "Reset All" : "全部清空重置";
            resetBtn.addEventListener("click", () => {
              state.planBoundResetConfirm = true;
              renderPlanSyncCard();
            });
            btnRow.append(resetBtn);
          } else {
            const confirmResetBtn = document.createElement("button");
            confirmResetBtn.type = "button";
            confirmResetBtn.className = "plan-bound-mini-btn danger";
            confirmResetBtn.disabled = repairBusy;
            confirmResetBtn.textContent = repairBusy ? "…" : (en ? "Confirm Reset All" : "确认全部清空重置");
            confirmResetBtn.addEventListener("click", () => runRepair("reset_all"));

            const cancelResetBtn = document.createElement("button");
            cancelResetBtn.type = "button";
            cancelResetBtn.className = "plan-bound-mini-btn";
            cancelResetBtn.disabled = repairBusy;
            cancelResetBtn.textContent = en ? "Cancel" : "取消";
            cancelResetBtn.addEventListener("click", () => {
              state.planBoundResetConfirm = false;
              renderPlanSyncCard();
            });
            btnRow.append(confirmResetBtn, cancelResetBtn);
          }

          box.append(btnRow);
          boundStateEl.append(box);
        } else if (boundStatus === "error") {
          boundStateEl.hidden = false;
          boundStateEl.dataset.tone = "error";
          const errSpan = document.createElement("span");
          errSpan.textContent =
            state.planBoundError || (en ? "Failed to load bound sites." : "加载已绑定站点失败");
          const retryBtn = document.createElement("button");
          retryBtn.type = "button";
          retryBtn.className = "plan-bound-mini-btn";
          retryBtn.textContent = en ? "Retry" : "重试";
          retryBtn.addEventListener("click", () => {
            refreshBoundPlanSites(true);
          });
          boundStateEl.append(errSpan, retryBtn);
        } else if (boundSites.length === 0) {
          boundStateEl.hidden = false;
          boundStateEl.textContent = en
            ? "No bound sites yet. Open a relay or console tab and click Auto-Sync Site for 5-min silent updates."
            : "尚未绑定自动同步站点；打开中转站或控制台后点「自动同步此站」，打开页面时每 5 分钟自动静默更新。";
        } else {
          boundStateEl.hidden = true;
        }
      }

      boundList.hidden = boundSites.length === 0 || boundStatus === "error" || boundStatus === "corrupted";
      boundList.replaceChildren();
      for (const site of boundSites) {
        const li = document.createElement("li");
        li.className = "plan-bound-item";

        const info = document.createElement("div");
        info.className = "plan-bound-info";

        const labelEl = document.createElement("span");
        labelEl.className = "plan-bound-label";
        labelEl.textContent = site.label || site.origin;
        labelEl.title = site.consoleUrl || site.origin;

        const metaEl = document.createElement("span");
        metaEl.className = "plan-bound-meta";
        const syncingThis = state.planBoundSyncingOrigins.has(site.origin);
        if (syncingThis) {
          metaEl.textContent = en ? "Syncing…" : "同步中…";
        } else if (site.lastError) {
          metaEl.dataset.tone = "error";
          metaEl.textContent = site.lastError;
        } else if (site.lastSummary) {
          metaEl.dataset.tone = "ok";
          const clock = site.lastSyncedAt ? `[${formatSyncClock(site.lastSyncedAt)}] ` : "";
          metaEl.textContent = `${clock}${site.lastSummary}`;
        } else {
          metaEl.textContent = en ? "Waiting for open console tab" : "已绑定，打开控制台页自动静默同步";
        }

        info.append(labelEl, metaEl);

        const actions = document.createElement("div");
        actions.className = "plan-bound-item-actions";

        const syncOneBtn = document.createElement("button");
        syncOneBtn.type = "button";
        syncOneBtn.className = "plan-bound-mini-btn";
        syncOneBtn.disabled = syncingThis || bindBusy;
        syncOneBtn.textContent = syncingThis ? "…" : (en ? "Sync" : "同步");
        syncOneBtn.addEventListener("click", async () => {
          if (state.planBoundSyncingOrigins.has(site.origin)) return;
          state.planBoundSyncingOrigins.add(site.origin);
          renderPlanSyncCard();
          try {
            const resp = await syncBoundPlanSite(site.origin);
            if (Array.isArray(resp?.sites)) {
              state.planBoundSites = resp.sites;
              state.planBoundStatus = "ready";
              state.planBoundError = "";
            }
            if (resp?.skipped && resp.reason === "no_open_tab") {
              showToast(
                en
                  ? "No open tab for this console. It will sync automatically once opened."
                  : "未检测到已打开的该站标签页，打开控制台后将自动静默同步"
              );
            } else if (resp?.skipped && resp.reason === "binding_revoked") {
              const permNote =
                resp.permissionState === "removed"
                  ? (en ? " and revoked site permission" : "并已撤销站点权限")
                  : (en ? " (site permission still retained)" : "（站点权限仍保留）");
              showToast(
                en
                  ? `Desktop revoked ${site.label}; stopped syncing${permNote}.`
                  : `桌面端已撤销「${site.label}」，已停止采集${permNote}`
              );
            } else if (resp?.ok) {
              showToast(en ? `Synced ${site.label}` : `已同步 ${site.label}`);
            } else {
              showToast(resp?.error || (en ? "Sync failed" : "同步失败"), "error");
            }
          } catch (err) {
            showToast(err?.message || (en ? "Sync failed" : "同步失败"), "error");
          } finally {
            state.planBoundSyncingOrigins.delete(site.origin);
            renderPlanSyncCard();
          }
        });

        const unbindBtn = document.createElement("button");
        unbindBtn.type = "button";
        unbindBtn.className = "plan-bound-mini-btn danger";
        unbindBtn.disabled = syncingThis || bindBusy;
        unbindBtn.textContent = en ? "Unbind" : "解绑";
        unbindBtn.addEventListener("click", async () => {
          if (state.planBoundSyncingOrigins.has(site.origin)) return;
          state.planBoundSyncingOrigins.add(site.origin);
          renderPlanSyncCard();
          try {
            const resp = await unbindPlanSite(site.origin);
            if (Array.isArray(resp?.sites)) {
              state.planBoundSites = resp.sites;
            } else {
              state.planBoundSites = state.planBoundSites.filter((s) => s.origin !== site.origin);
            }
            state.planBoundStatus = "ready";
            state.planBoundError = "";
            const permResult = await removeSingleOriginPermissionWithVerify(site.origin ? `${site.origin}/*` : "");
            showToast(
              formatUnbindPermissionToast(site.label || site.origin, permResult, Boolean(resp?.schedulePending), en)
            );
            prewarmActiveTabForPlanBind().catch(() => null);
          } catch (err) {
            showToast(err?.message || (en ? "Unbind failed" : "解绑失败"), "error");
          } finally {
            state.planBoundSyncingOrigins.delete(site.origin);
            renderPlanSyncCard();
          }
        });

        actions.append(syncOneBtn, unbindBtn);
        li.append(info, actions);
        boundList.append(li);
      }
    }
  }

  async function refreshBoundPlanSites(showLoading = false) {
    if (showLoading || (state.planBoundStatus === "loading" && state.planBoundSites.length === 0)) {
      state.planBoundStatus = "loading";
      state.planBoundError = "";
      renderPlanSyncCard();
    }
    try {
      state.planBoundSites = await listBoundPlanSites();
      state.planBoundStatus = "ready";
      state.planBoundError = "";
      state.planBoundRepairPreview = null;
      state.planBoundResetConfirm = false;
    } catch (err) {
      if (err?.code === "corrupted_store") {
        state.planBoundStatus = "corrupted";
        state.planBoundError =
          err?.message || (getLang() === "en" ? "Bound site store is corrupted." : "站点绑定记录已损坏，请先修复");
        state.planBoundResetConfirm = false;
        try {
          state.planBoundRepairPreview = await previewBoundPlanSitesRepair();
        } catch {
          state.planBoundRepairPreview = null;
        }
      } else {
        state.planBoundStatus = "error";
        state.planBoundError =
          err?.message || (getLang() === "en" ? "Failed to load bound sites." : "加载已绑定站点失败");
        state.planBoundRepairPreview = null;
      }
    }
    renderPlanSyncCard();
  }

  function setupPlanSyncControls() {
    $("plan-sync-now")?.addEventListener("click", async () => {
      if (state.planSyncState.status === "loading") return;
      const en = getLang() === "en";
      state.planSyncState = {
        status: "loading",
        summary: "",
        error: "",
        updatedAt: null,
      };
      renderPlanSyncCard();
      try {
        const res = await syncActiveTabPlanQuota();
        state.planSyncState = {
          status: "success",
          summary: res?.summary || (en ? "Synced to Axon" : "已同步到本机智枢"),
          error: "",
          updatedAt: res?.updated_at_ms || Date.now(),
        };
        showToast(en ? "Plan quota synced to Axon" : "套餐额度已同步到智枢");
      } catch (err) {
        const msg = err?.message || (en ? "Failed to sync current page quota" : "同步当前页套餐额度失败");
        state.planSyncState = {
          status: "error",
          summary: "",
          error: msg,
          updatedAt: null,
        };
        showToast(msg, "error");
      } finally {
        renderPlanSyncCard();
      }
    });

    const prewarmExt = globalThis.browser ?? globalThis.chrome;
    window.addEventListener("focus", () => {
      prewarmActiveTabForPlanBind().catch(() => null);
    });
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) prewarmActiveTabForPlanBind().catch(() => null);
    });
    $("plan-bind-site")?.addEventListener("pointerenter", () => {
      prewarmActiveTabForPlanBind().catch(() => null);
    });
    $("plan-bind-site")?.addEventListener("focus", () => {
      prewarmActiveTabForPlanBind().catch(() => null);
    });
    try {
      prewarmExt?.tabs?.onActivated?.addListener?.(() => {
        prewarmActiveTabForPlanBind().catch(() => null);
      });
      prewarmExt?.tabs?.onUpdated?.addListener?.((_tabId, changeInfo, tab) => {
        if (changeInfo?.status === "complete" && tab?.active) {
          prewarmActiveTabForPlanBind().catch(() => null);
        }
      });
    } catch {}

    $("plan-bind-site")?.addEventListener("click", async () => {
      if (state.planBindBusy || state.planSyncState.status === "loading") return;
      const en = getLang() === "en";
      if (state.planBoundStatus === "corrupted") {
        showToast(
          en
            ? "Bound site store is corrupted. Repair it before adding new sites."
            : "绑定记录存在损坏，请先在下方完成修复后再绑定新站点",
          "error"
        );
        return;
      }

      // Firefox 用户手势约束：在任何 await 之前，基于预热缓存同步发起 permissions.request
      const prewarm = state.planBindPrewarm;
      const prewarmTab = prewarm?.tabInfo || null;
      const prewarmPattern = prewarmTab?.originPattern || "";
      const cachedSites = Array.isArray(state.planBoundSites) ? state.planBoundSites : [];
      const cachedAtCap =
        state.planBoundStatus === "ready" &&
        Boolean(prewarmTab?.origin) &&
        !cachedSites.some((s) => s.origin === prewarmTab.origin) &&
        cachedSites.length >= 16;
      if (cachedAtCap) {
        showToast(
          en
            ? "Maximum 16 bound auto-sync sites reached. Unbind an unused site first."
            : "最多支持绑定 16 个自动同步站点，请先解绑不常用站点后再试",
          "error"
        );
        return;
      }

      let requestedOriginPattern = "";
      let permissionRequestPromise = null;
      if (IS_LIVE && prewarmPattern && prewarm.hasPermission === false) {
        requestedOriginPattern = prewarmPattern;
        permissionRequestPromise = requestSingleOriginPermission(prewarmPattern);
      }

      state.planBindBusy = true;
      renderPlanSyncCard();
      let newlyGrantedOriginPattern = "";
      try {
        if (permissionRequestPromise) {
          const granted = await permissionRequestPromise;
          if (!granted) {
            throw new Error(
              en ? "Permission declined; auto-sync binding cancelled." : "未授予该站点权限，已取消自动同步绑定"
            );
          }
          newlyGrantedOriginPattern = requestedOriginPattern;
        }

        // 授权后（或预热缺失时）复核当前活动标签页与 origin，改站即停
        const tabInfo = await getActiveTabForPlanBind();
        if (requestedOriginPattern && tabInfo.originPattern !== requestedOriginPattern) {
          throw new Error(
            en
              ? "Active tab changed during permission prompt; binding cancelled."
              : "授权期间目标站点已变更，已取消自动同步绑定"
          );
        }

        // 复核绑定列表健康状态与 16 站上限
        const existingSites = await listBoundPlanSites();
        state.planBoundSites = existingSites;
        state.planBoundStatus = "ready";
        state.planBoundError = "";
        const alreadyBound = existingSites.some((s) => s.origin === tabInfo.origin);
        if (!alreadyBound && existingSites.length >= 16) {
          throw new Error(
            en
              ? "Maximum 16 bound auto-sync sites reached. Unbind an unused site first."
              : "最多支持绑定 16 个自动同步站点，请先解绑不常用站点后再试"
          );
        }

        if (IS_LIVE && !requestedOriginPattern) {
          const hadPermissionBefore = await hasSingleOriginPermission(tabInfo.originPattern);
          if (!hadPermissionBefore) {
            state.planBindPrewarm = { tabInfo, hasPermission: false, updatedAt: Date.now() };
            let granted = false;
            try {
              granted = await requestSingleOriginPermission(tabInfo.originPattern);
            } catch (permErr) {
              const msg = String(permErr?.message ?? permErr ?? "");
              if (/user input|gesture/i.test(msg)) {
                throw new Error(
                  en
                    ? `Target site ${tabInfo.host} is ready. Click Auto-Sync Site once more to confirm permission.`
                    : `已定位目标站点「${tabInfo.host}」，请再次点击「自动同步此站」确认浏览器授权`
                );
              }
              throw permErr;
            }
            if (!granted) {
              throw new Error(
                en ? "Permission declined; auto-sync binding cancelled." : "未授予该站点权限，已取消自动同步绑定"
              );
            }
            newlyGrantedOriginPattern = tabInfo.originPattern;
            // 授权后再次复核活动标签页，改站即停
            const verifiedAfterGrant = await getActiveTabForPlanBind();
            if (verifiedAfterGrant.origin !== tabInfo.origin) {
              throw new Error(
                en
                  ? "Active tab changed during permission prompt; binding cancelled."
                  : "授权期间目标站点已变更，已取消自动同步绑定"
              );
            }
          }
        }

        // 拆分副作用：1) 只读预览采集（绝不提前向桌面推送）
        const previewRes = await previewPlanQuotaForTab(tabInfo);
        if (previewRes.origin && previewRes.origin !== tabInfo.origin) {
          throw new Error(
            en ? "Site origin changed during inspection; binding cancelled." : "采集期间页面来源已变化，已取消绑定"
          );
        }

        // 2) 先落盘绑定（落盘失败不会产生孤儿推送）
        const bindResp = await bindPlanSite({
          id: previewRes.provider_id,
          origin: previewRes.origin || tabInfo.origin,
          consoleUrl: previewRes.console_url || tabInfo.consoleUrl,
          label: previewRes.label || tabInfo.host,
          adapterHint: previewRes.adapter_hint || "generic",
          lastSyncedAt: null,
          lastSummary: "",
          lastError: "",
        });
        // A successful storage commit owns the permission even if scheduling or initial push fails.
        newlyGrantedOriginPattern = "";
        if (Array.isArray(bindResp?.sites)) {
          state.planBoundSites = bindResp.sites;
          state.planBoundStatus = "ready";
          state.planBoundError = "";
        }

        // 3) 再显式向桌面推送首次额度快照（explicit_bind: true）
        const pushResp = await pushBoundPlanSitePayload(
          previewRes.origin || tabInfo.origin,
          previewRes.payload,
          { explicitBind: true }
        );
        if (Array.isArray(pushResp?.sites)) {
          state.planBoundSites = pushResp.sites;
          state.planBoundStatus = "ready";
          state.planBoundError = "";
        }

        if (!pushResp?.ok) {
          const pushErr = pushResp?.error || (en ? "Desktop unreachable" : "桌面端暂不可达");
          const notice = bindResp?.schedulePending
            ? (en
                ? `Site saved. Initial desktop push failed (${pushErr}) and timer setup is pending.`
                : `站点已保存，但首次推送失败（${pushErr}），且定时任务待恢复`)
            : (en
                ? `Site saved. Initial desktop push failed (${pushErr}); will retry automatically.`
                : `站点已保存，但首次推送失败（${pushErr}），待桌面端在线后自动重试`);
          state.planSyncState = {
            status: "error",
            summary: "",
            error: notice,
            updatedAt: null,
          };
          showToast(notice, "error");
          return;
        }

        if (bindResp?.schedulePending) {
          const notice = en
            ? "Site saved and synced once. Timer setup pending."
            : "已绑定并同步一次，定时任务待恢复";
          state.planSyncState = {
            status: "success",
            summary: notice,
            error: "",
            updatedAt: pushResp?.updated_at_ms || previewRes?.collected_at_ms || Date.now(),
          };
          showToast(notice);
          return;
        }

        state.planSyncState = {
          status: "success",
          summary: pushResp?.summary || previewRes?.summary || (en ? "Bound & synced" : "已绑定并完成首次同步"),
          error: "",
          updatedAt: pushResp?.updated_at_ms || previewRes?.collected_at_ms || Date.now(),
        };
        showToast(
          en
            ? `Bound ${previewRes.label} for 5-min silent auto-sync`
            : `已绑定「${previewRes.label}」，打开控制台后每 5 分钟自动静默同步`
        );
      } catch (err) {
        if (err?.code === "corrupted_store") {
          refreshBoundPlanSites(false).catch(() => null);
        }
        let revokeNote = "";
        if (newlyGrantedOriginPattern) {
          const permRevoke = await removeSingleOriginPermissionWithVerify(newlyGrantedOriginPattern);
          if (!permRevoke.revoked && permRevoke.state !== "shared") {
            revokeNote = en
              ? " (site permission may still be retained in browser settings)"
              : "（浏览器站点权限可能仍保留，可在扩展权限中手动收回）";
          }
        }
        const msg = `${err?.message || (en ? "Failed to bind site for auto-sync" : "绑定自动同步失败")}${revokeNote}`;
        state.planSyncState = {
          status: "error",
          summary: "",
          error: msg,
          updatedAt: null,
        };
        showToast(msg, "error");
      } finally {
        state.planBindBusy = false;
        renderPlanSyncCard();
        prewarmActiveTabForPlanBind().catch(() => null);
      }
    });
  }

  return {
    prewarmActiveTabForPlanBind,
    renderPlanSyncCard,
    refreshBoundPlanSites,
    setupPlanSyncControls,
  };
}

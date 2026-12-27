import {
  classifyActionableError,
  ipc,
  isTauriRuntime,
  type MonitorSnapshot,
  type RecoveryActionKind,
} from '../shared/ipc.ts';
import {
  byId,
  domEl as mk,
  evOn,
  formatBurnEta,
  formatLimitWindowLabel,
  formatRelativeTime,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getVendorLabel,
} from '../shared/format.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { isSafeConsoleUrl } from './home_custom_plans.ts';
import {
  appStore,
  coreCtrl,
  fail,
  failMsg,
  isStale,
  mkBtn,
  mkBusyBtn,
  quotaStore,
  renderTechErrorBox,
  routerCtrl,
  settingsCtrl,
  setTxt,
  toast,
  type PanelCtx,
} from './ctx.ts';

export interface HomeLimitsDeps {
  triggerForceScan: () => void;
  renderMonitorSnapshot: (snap: MonitorSnapshot) => void;
  renderLimitCredsList: () => void;
  openExternalSafe: (url: string) => Promise<void>;
  pruneBrowserPushCache: (planId: string) => void;
}

export interface HomeLimitsController {
  executeRecoveryAction: (kind: RecoveryActionKind, providerId?: string) => Promise<void>;
  renderLimitsCard: () => void;
  refreshAllLimits: (okMsg: string, errMsg: string) => void;
}

export function createHomeLimitsController(
  ctx: PanelCtx,
  deps: HomeLimitsDeps,
): HomeLimitsController {
  const { s } = ctx;

  const executeRecoveryAction = async (kind: RecoveryActionKind, providerId?: string) => {
    if (!isTauriRuntime()) return toast('预览模式暂不支持该修复操作');
    const handlers: Partial<Record<RecoveryActionKind, () => Promise<void> | void>> = {
      fast_scan_30d: async () => {
        deps.renderMonitorSnapshot(await ipc.setMonitorFastScanMode(true));
        toast('已开启极速近 30 天扫描模式');
      },
      clear_scan_cache: async () => {
        deps.renderMonitorSnapshot(await ipc.clearTokscaleCache());
        toast('已清理扫描缓存并完成重扫');
      },
      retry_scan: () => deps.triggerForceScan(),
      retry_request: () => deps.triggerForceScan(),
      retry_limit: async () => {
        const limits = await ipc.refreshLimits(providerId ?? null);
        quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
        renderLimitsCard();
        deps.renderLimitCredsList();
        toast('已完成套餐额度重测');
      },
      mute_limit_provider: async () => {
        if (!providerId) return;
        const snap = await ipc.muteLimitProvider(providerId, true);
        const appSnap = appStore.get();
        if (appSnap?.config.monitor) {
          const prev = appSnap.config.monitor.muted_limit_providers ?? [];
          if (!prev.includes(providerId)) appSnap.config.monitor.muted_limit_providers = [...prev, providerId];
        }
        deps.renderMonitorSnapshot(snap);
        toast('已暂不提醒该套餐额度告警');
      },
      open_hub_wizard: () => routerCtrl.openHub('home'),
      open_limit_config: () => settingsCtrl.openSetGroup('monitor'),
      open_net_diag: () => settingsCtrl.openSetGroup('bridge'),
    };
    try {
      await handlers[kind]?.();
    } catch (err) {
      failMsg('执行修复操作失败')(err);
    }
  };

  const renderLimitsCard = () => {
    const list = byId('limits-list');
    if (!list) return;
    list.replaceChildren();

    const monSnap = quotaStore.getSnap();
    if (monSnap.loading && monSnap.limits.length === 0) {
      setTxt('limits-meta', '探测中…');
      list.append(mk('div', 'skeleton-line'), mk('div', 'skeleton-line'));
      return;
    }

    const appSnap = appStore.get();
    const cardEl = byId('card-limits');
    const mutedIds = new Set(appSnap?.config.monitor?.muted_limit_providers ?? []);
    const activeLimits = monSnap.limits.filter(
      (p) =>
        !(mutedIds.has(p.id) && p.status !== 'ok') &&
        (p.status !== 'unconfigured' || p.windows.length > 0 || Boolean(p.unavailable_reason)),
    );
    const limitsMetaEl = byId('limits-meta');
    if (limitsMetaEl) {
      limitsMetaEl.textContent = activeLimits.length > 0 ? `${activeLimits.length} 家已接入` : '未配置';
      limitsMetaEl.title = activeLimits.length > 0 ? `${activeLimits.length} 家已接入 · 按最快用完排序` : '';
    }
    if (cardEl) cardEl.classList.toggle('is-compact-empty', activeLimits.length === 0);

    if (activeLimits.length === 0) {
      const strip = mk('div', 'limits-empty-strip');
      const allowScan = appSnap?.config.monitor?.allow_third_party_cred_scan ?? true;
      strip.append(
        mk(
          'span',
          'limits-empty-txt',
          allowScan ? '暂未接入套餐额度 · 点击配置或自动探测' : '已关闭本机额度读取 · 只在自己电脑查余额，绝不上传或保存任何账号密码',
        ),
      );
      if (!allowScan && isTauriRuntime()) {
        const allowBtn = mkBtn('mini-link', '授权读取额度');
        evOn(allowBtn, 'click', () => {
          void ipc
            .updateMonitorConfig({ allow_third_party_cred_scan: true })
            .then((snap) => coreCtrl.commit(snap))
            .then(() => {
              toast('已授权扫描本机 AI 客户端额度');
              deps.triggerForceScan();
            })
            .catch(fail);
        });
        strip.append(allowBtn);
      }
      const goBtn = mkBtn('mini-link', '探测 / 配置 ›');
      evOn(goBtn, 'click', () => settingsCtrl.openSetGroup('monitor'));
      strip.append(goBtn);
      list.append(strip);
      return;
    }

    for (const provider of activeLimits) {
      const card = mk('div', 'limit-provider-card');
      const head = mk('div', 'limit-provider-head');
      const left = mk('div', 'limit-provider-left');
      const icon = createBrandIconElement(provider.id, { label: provider.label, size: 18 });
      const name = mk('span', 'limit-provider-name', provider.label || getVendorLabel(provider.id));
      name.title = provider.label || provider.id;
      left.append(icon, name);
      if (provider.plan_label) left.append(mk('span', 'limit-plan-tag', provider.plan_label));
      const isPush = provider.credential_source === 'browser_push';
      if (isPush) left.append(mk('span', 'limit-plan-tag', '网页同步'));

      const isUnavail = provider.status === 'unavailable' || Boolean(provider.unavailable_reason);
      const pushTime = isPush && provider.updated_at_ms > 0 ? formatRelativeTime(provider.updated_at_ms) : '';
      const stalePush = Boolean(pushTime) && provider.status === 'ok' && Date.now() - provider.updated_at_ms > 1_800_000;
      const statusLabel = isUnavail
        ? '暂不可查'
        : stalePush
          ? '同步已过期'
          : provider.status === 'ok'
            ? '实时'
            : provider.status === 'cached'
              ? '离线缓存'
              : provider.status === 'error'
                ? '异常'
                : '未配置';
      const statusTag = mk('span', `limit-status-tag ${isUnavail || stalePush ? 'cached' : provider.status}`, statusLabel);
      const tipMsg = stalePush
        ? `同步已过期(${pushTime})，请用扩展重推`
        : provider.unavailable_reason || provider.error_message || (pushTime ? `同步于 ${pushTime}` : '');
      if (tipMsg) statusTag.title = tipMsg;
      head.append(left, statusTag);
      card.append(head);

      if (provider.windows.length === 0 && (isUnavail || provider.error_message)) {
        const rawErr = provider.error_message || provider.unavailable_reason || '这个渠道暂时查不到余额';
        const hint = classifyActionableError(rawErr, 'limits');
        const box = mk('div', 'small muted');
        if (isUnavail && !provider.error_message) {
          box.textContent = rawErr;
          box.title = rawErr;
        } else {
          renderTechErrorBox(box, hint.title, hint.detail);
        }
        card.append(box);
      } else {
        for (const win of provider.windows) {
          const item = mk('div', 'limit-window-item');
          const row = mk('div', 'limit-window-row');
          const resetInfo = win.reset_at_unix ? formatResetCountdown(win.reset_at_unix, win.reset_text) : win.reset_text;
          const shortLbl = formatLimitWindowLabel(win.label);
          const lbl = mk('span', 'limit-window-lbl', `${shortLbl} · ${resetInfo}`);
          lbl.title = `${win.label} (${resetInfo})`;
          const rem = Math.max(0, Math.min(100, Math.round(win.remaining_percent)));
          const valParts = [`余 ${rem}%`];
          if (win.balance_text) valParts.push(win.balance_text);
          const eta = formatBurnEta(win.burn_rate_per_hour, win.remaining_percent, 48, true);
          if (eta) valParts.push(eta);
          row.append(lbl, mk('span', 'limit-window-val', valParts.join(' · ')));

          const track = mk('div', 'limit-track');
          const fill = mk('div', `limit-fill ${rem <= 15 ? 'danger' : rem <= 35 ? 'warn' : 'good'}`);
          fill.style.width = `${rem}%`;
          fill.style.background = getQuotaRemainingGradient(rem, document.documentElement.dataset.theme === 'light');
          track.append(fill);
          item.append(row, track);
          card.append(item);
        }
      }
      const inlineActs = mk('div', 'limit-inline-actions');
      if (provider.windows.length === 0 && (isUnavail || provider.error_message) && isTauriRuntime()) {
        inlineActs.append(
          mkBusyBtn('重测', false, () => executeRecoveryAction('retry_limit', provider.id), inlineActs),
          mkBusyBtn('暂不提醒', false, () => executeRecoveryAction('mute_limit_provider', provider.id), inlineActs),
        );
      }
      const consoleUrl = isSafeConsoleUrl(provider.console_url) ? provider.console_url.trim() : null;
      if (consoleUrl) {
        const openBtn = mkBusyBtn('控制台', false, () => deps.openExternalSafe(consoleUrl), inlineActs);
        openBtn.title = '打开原站控制台查看明细/充值';
        inlineActs.append(openBtn);
      }
      if (isPush) {
        const pushRevokeHint = '等待网页桥确认停采，旧扩展请在扩展内解绑';
        const rmBtn = mkBusyBtn('移除', false, async () => {
          try {
            const limits = await ipc.deleteCustomApiPlan(provider.id, { source: 'browser_push' });
            quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
            deps.pruneBrowserPushCache(provider.id);
            renderLimitsCard();
            deps.renderLimitCredsList();
            toast(`已移除「${provider.label || provider.id}」并停止本机接收（${pushRevokeHint}）`);
          } catch (err) { failMsg('移除失败')(err); }
        }, inlineActs);
        rmBtn.title = `停止本机接收并移除卡片（${pushRevokeHint}）`;
        inlineActs.append(rmBtn);
      }
      if (inlineActs.children.length > 0) card.append(inlineActs);
      list.append(card);
    }
  };

  const refreshAllLimits = (okMsg: string, errMsg: string) => {
    const limSeq = ++s.lSeq;
    const reqWsId = appStore.get()?.active_workspace_id ?? '';
    void ipc.refreshLimits(null).then((limits) => {
      if (limSeq !== s.lSeq || isStale(reqWsId)) return;
      quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
      renderLimitsCard();
      deps.renderLimitCredsList();
      toast(okMsg);
    }).catch(failMsg(errMsg));
  };

  return { executeRecoveryAction, renderLimitsCard, refreshAllLimits };
}

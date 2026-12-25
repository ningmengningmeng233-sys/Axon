/* Lucian UX/UI Prompt #039,#472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import { filterEntriesByPeriod, middleEllipsisModel } from '../shared/analytics.ts';
import { renderBrandIconHtml } from '../shared/brand_icons.ts';
import {
  byId,
  evOn,
  formatBurnEta,
  formatCompactTokens,
  formatExactTokens,
  formatRelativeTime,
  formatResetCountdown,
  getQuotaRemainingGradient,
  getUsageIntensityGradient,
  getVendorLabel,
  setAttr,
} from '../shared/format.ts';
import { isReducedMotion } from '../shared/glisse_glass.ts';
import { renderIconHtml, type IconName } from '../shared/icons.ts';
import {
  classifyActionableError,
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type ActionableErrorHint,
  type LimitProviderStatus,
  type MonitorSnapshot,
  type RecoveryActionKind,
} from '../shared/ipc.ts';
import { animateRollingText } from '../shared/ui_moments.ts';
import {
  clientColor,
  displayColor,
  escapeXml,
  heatmapSvg,
  localDayKey,
  mergeModelUsageItems,
  modelColor,
  rollingYearHeatmap,
  weekStartKey,
  type DailyChartEntry,
} from './charts.ts';
import {
  applyBarScales,
  bindSeg,
  buildDailyEntries,
  dashPrefs,
  formatCost,
  formatMetricVal,
  hooks,
  isUsagePeriod,
  PERIOD_LABELS,
  runBtnTask,
  showToast,
  state,
} from './ctx.ts';
import { hideTooltip, showHeatTooltip } from './tooltips.ts';

export interface DashboardBannerModel {
  visible: boolean;
  tone: 'error' | 'warn' | 'soft';
  icon: IconName;
  message: string;
  detail: string | null;
  actions: Array<{ kind: RecoveryActionKind; label: string; primary?: boolean }>;
  dismissible?: boolean;
}

export function buildDashboardErrorBannerModel(
  snapshot: MonitorSnapshot,
  opts: { dailyBudgetAmount: number; dailyBudgetCurrency: 'CNY' | 'USD'; dismissedFallbackNote?: string },
): DashboardBannerModel {
  if (snapshot.last_error) {
    const hint = classifyActionableError(snapshot.last_error, 'scan');
    return {
      visible: true,
      tone: hint.category === 'local_scan_timeout' ? 'warn' : 'error',
      icon: hint.category === 'local_scan_timeout' ? 'bolt' : 'warning',
      message: hint.title,
      detail: hint.detail,
      actions: hint.actions,
    };
  }

  const fallbackNote = snapshot.scan_fallback_note?.trim() ?? '';
  if (fallbackNote && fallbackNote !== (opts.dismissedFallbackNote ?? '')) {
    return {
      visible: true,
      tone: 'soft',
      icon: 'info',
      message: fallbackNote,
      detail: null,
      actions: [{ kind: 'clear_scan_cache', label: '清理缓存恢复全量' }],
      dismissible: true,
    };
  }

  const todayCostUsd = snapshot.periods.today?.cost_usd ?? 0;
  const rate = snapshot.usd_to_cny || 7.2;
  const todayBudgetCurrency = opts.dailyBudgetCurrency === 'USD' ? todayCostUsd : todayCostUsd * rate;
  if (opts.dailyBudgetAmount > 0 && todayBudgetCurrency >= opts.dailyBudgetAmount) {
    const sym = opts.dailyBudgetCurrency === 'USD' ? '$' : '¥';
    return {
      visible: true,
      tone: 'warn',
      icon: 'warning',
      message: `今日 AI 花费 (${sym}${todayBudgetCurrency.toFixed(2)}) 已达到预设上限 ${sym}${opts.dailyBudgetAmount}`,
      detail: null,
      actions: [],
    };
  }

  if (
    snapshot.limits.some((p) =>
      p.windows.some((w) => w.burn_rate_per_hour != null && w.burn_rate_per_hour >= 40 && w.remaining_percent <= 35),
    )
  ) {
    return {
      visible: true,
      tone: 'warn',
      icon: 'flame',
      message: '检测到部分套餐额度消耗速度较快，建议留意余量防断流',
      detail: null,
      actions: [{ kind: 'retry_limit', label: '刷新额度' }],
    };
  }

  return { visible: false, tone: 'soft', icon: 'info', message: '', detail: null, actions: [] };
}

export function buildLimitCardErrorHint(provider: LimitProviderStatus): ActionableErrorHint | null {
  if (provider.status === 'unavailable' || Boolean(provider.unavailable_reason)) return null;
  if (provider.status !== 'error' && !(provider.status === 'cached' && provider.error_message)) {
    return null;
  }
  const raw = provider.error_message || `${provider.label} 额度探测超时`;
  return classifyActionableError(raw, 'limits');
}

export function updateHeaderStatus(): void {
  const pill = byId('dashStatusPill');
  const loadingBar = byId('dashLoadingBar');
  const errorBar = byId('dashErrorBar') ?? byId('dashWarningBanner');
  const currencyBtn = byId('currencyToggle');

  if (currencyBtn) {
    for (const btn of currencyBtn.querySelectorAll<HTMLButtonElement>('[data-currency]')) {
      const on = btn.dataset.currency === state.sn.currency;
      btn.classList.toggle('active', on);
      setAttr(btn, 'aria-pressed', String(on));
    }
  }

  const isBusy = state.rf || state.sn.loading;
  if (loadingBar) loadingBar.hidden = !isBusy;

  if (pill) {
    if (isBusy) {
      pill.dataset.state = 'loading';
      pill.textContent = '扫描中…';
      pill.title = '正在后台扫描本机 AI 工具与套餐额度';
    } else if (state.sn.last_error) {
      pill.dataset.state = 'cached';
      pill.textContent = '离线缓存';
      pill.title = '用量扫描遇到异常，当前暂用本地缓存';
    } else if (state.sn.fast_scan_active) {
      pill.dataset.state = 'live';
      pill.textContent = '极速同步';
      pill.title = `已启用近 30 天极速扫描 · ${state.sn.last_scan_ms > 0 ? formatRelativeTime(state.sn.last_scan_ms) : '就绪'}`;
    } else if (state.sn.last_scan_ms > 0) {
      pill.dataset.state = 'live';
      pill.textContent = '已同步';
      pill.title = `最近同步 · ${formatRelativeTime(state.sn.last_scan_ms)}`;
    } else {
      pill.dataset.state = 'idle';
      pill.textContent = '待扫描';
      pill.title = '点击右上角立即扫描';
    }
  }

  if (errorBar) {
    const banner = buildDashboardErrorBannerModel(state.sn, {
      dailyBudgetAmount: dashPrefs.ba,
      dailyBudgetCurrency: dashPrefs.bc,
      dismissedFallbackNote: dashPrefs.dn,
    });
    errorBar.classList.toggle('is-soft', banner.tone === 'soft');
    errorBar.classList.toggle('is-error', banner.tone === 'error');
    if (banner.visible) {
      const detailHtml = banner.detail
        ? `<details class="tech-details"><summary>技术详情</summary><pre>${escapeXml(banner.detail)}</pre></details>`
        : '';
      const actionsHtml = [
        ...banner.actions.map(
          (a) =>
            `<button class="${a.primary ? 'dash-btn-primary' : 'dash-mini-btn'}" type="button" data-recover-action="${escapeXml(a.kind)}">${escapeXml(a.label)}</button>`,
        ),
        ...(banner.dismissible
          ? [`<button class="dash-mini-btn" type="button" data-dismiss-fallback="1">知道了</button>`]
          : []),
      ].join('');
      errorBar.innerHTML =
        `<div class="dash-warn-main">`
        + `<div class="dash-warn-line">${renderIconHtml(banner.icon, { size: 14 })}<span>${escapeXml(banner.message)}</span></div>`
        + detailHtml
        + `</div>`
        + (actionsHtml ? `<div class="dash-warn-actions">${actionsHtml}</div>` : '');
      errorBar.hidden = false;
    } else {
      errorBar.hidden = true;
      errorBar.innerHTML = '';
    }
  }
}

export async function runRecoveryAction(kind: RecoveryActionKind, btn?: HTMLElement): Promise<void> {
  if (!isTauriRuntime()) {
    showToast('当前为静态预览模式，桌面运行时可执行一键修复');
    return;
  }
  if (btn instanceof HTMLButtonElement) btn.disabled = true;
  try {
    switch (kind) {
      case 'clear_scan_cache': {
        state.sn = await ipc.clearTokscaleCache();
        dashPrefs.dn = '';
        showToast('已清理扫描缓存并重新完成扫描');
        hooks.renderAll();
        break;
      }
      case 'fast_scan_30d': {
        state.sn = await ipc.setMonitorFastScanMode(true);
        dashPrefs.dn = '';
        showToast('已开启极速近 30 天扫描并完成同步');
        hooks.renderAll();
        break;
      }
      case 'retry_scan':
      case 'retry_request': {
        await hooks.triggerRefresh(true);
        break;
      }
      case 'retry_limit': {
        const limits = await ipc.refreshLimits(null);
        state.sn = { ...state.sn, limits };
        showToast('已重测套餐额度');
        hooks.renderAll();
        break;
      }
      default: {
        showToast('请在主面板「设置」中完成对应配置与自诊');
        break;
      }
    }
  } catch (err) {
    showToast(`执行修复失败：${formatIpcError(err)}`);
  } finally {
    if (btn instanceof HTMLButtonElement) btn.disabled = false;
  }
}

export function renderOverview(): void {
  const cardsEl = byId('dashCards');
  const heatmapEl = byId('dashHeatmap');
  const breakdownEl = byId('dashBreakdown');
  const limitsEl = byId('dashLimitsGrid');
  const limitsMeta = byId('limitsMetaText');
  const heatmapSubMeta = byId('heatmapSubMeta');
  if (!cardsEl || !heatmapEl || !breakdownEl || !limitsEl) return;

  const { periods, kpis, limits } = state.sn;
  const bucket = periods[state.op] ?? periods.all;
  const prefix = PERIOD_LABELS[state.op] ?? '累计';

  const dailyEntries = buildDailyEntries();
  const periodEntries = filterEntriesByPeriod(dailyEntries, state.op, localDayKey(), weekStartKey);
  const activeDays = periodEntries.filter(
    (entry) => entry.tokens > 0 || entry.cost > 0,
  ).length;
  const peakDayEntry = periodEntries.reduce<DailyChartEntry | null>(
    (best, entry) => (!best || entry.tokens > best.tokens ? entry : best),
    null,
  );

  const mergedBucketModels = mergeModelUsageItems(bucket.models);
  const topClient = [...bucket.clients].sort((a, b) => b.total_tokens - a.total_tokens)[0];
  const topModel = [...mergedBucketModels].sort((a, b) => b.total_tokens - a.total_tokens)[0];

  const kpiRows: Array<[string, string, string]> = [
    [`${prefix}消耗用量`, formatCompactTokens(bucket.total_tokens), `精确值：${formatExactTokens(bucket.total_tokens)} 字数单位`],
    [`${prefix}费用 (${state.sn.currency})`, formatCost(bucket.cost_usd), `精确费用：${formatCost(bucket.cost_usd)}`],
    [`${prefix}活跃天数`, `${activeDays} 天`, `${prefix}消息/调用 ${formatExactTokens(bucket.message_count)} 次`],
    [`${prefix}单日峰值`, formatCompactTokens(peakDayEntry?.tokens ?? 0), peakDayEntry ? `峰值日期：${peakDayEntry.date}` : '暂无峰值记录'],
    ['当前连续', `${kpis.current_streak} 天`, `最长连续 ${kpis.longest_streak} 天`],
    [`${prefix}主力工具`, topClient ? topClient.label || getVendorLabel(topClient.id, '—') : '—', topClient ? `${topClient.label || topClient.id} · ${formatExactTokens(topClient.total_tokens)} 字数单位` : '暂无主力工具'],
    [`${prefix}主力模型`, topModel ? middleEllipsisModel(topModel.model, 36) : '—', topModel ? `${topModel.model} (${topModel.provider}) · ${formatExactTokens(topModel.total_tokens)} 字数单位` : '暂无模型记录'],
    ['智枢帮你省下', `${formatCompactTokens(kpis.lingoball_saved_tokens)} Tokens`, `智枢累计帮你省下 ${formatExactTokens(kpis.lingoball_saved_tokens)} Tokens（${kpis.lingoball_calls} 次重复读取省流）`],
  ];

  const existingCards = Array.from(cardsEl.children).filter(
    (node): node is HTMLElement => node instanceof HTMLElement && node.classList.contains('dash-card'),
  );
  if (existingCards.length === kpiRows.length) {
    kpiRows.forEach(([label, value, tip], idx) => {
      const card = existingCards[idx];
      card.title = tip;
      const vEl = card.querySelector<HTMLElement>('.dash-card-v');
      const kEl = card.querySelector<HTMLElement>('.dash-card-k');
      if (vEl) { vEl.title = tip; animateRollingText(vEl, value); }
      if (kEl && kEl.textContent !== label) kEl.textContent = label;
    });
  } else {
    cardsEl.innerHTML = kpiRows
      .map(([label, value, tip]) => `<div class="dash-card" title="${escapeXml(tip)}"><span class="dash-card-v" title="${escapeXml(tip)}">${escapeXml(value)}</span><span class="dash-card-k">${escapeXml(label)}</span></div>`)
      .join('');
  }
  cardsEl.style.gridTemplateColumns = '';

  state.dm = new Map(dailyEntries.map((d) => [d.date, { tokens: d.tokens, cost: d.cost }]));

  const todayKey = localDayKey();
  const metric = state.hm;
  const intensityKey = metric === 'cost' ? 'costIntensity' : 'tokenIntensity';
  const availW = Math.max(280, heatmapEl.clientWidth || 900);
  const approxWeeks = 54;
  const gap = availW < 520 ? 2 : 3;
  const cellSize = Math.max(5, Math.min(18, (availW - (approxWeeks - 1) * gap) / approxWeeks));
  const heat = rollingYearHeatmap(dailyEntries, {
    endDate: todayKey,
    daysWindow: 370,
    cell: cellSize,
    gap,
    intensityKey,
  });
  let heatActiveDays = 0;
  let heatTotal = 0;
  for (const c of heat.cells) {
    const day = state.dm.get(c.date);
    if (day && (day.tokens > 0 || day.cost > 0)) heatActiveDays += 1;
    heatTotal += day ? (metric === 'cost' ? day.cost : day.tokens) : 0;
  }
  if (heatmapSubMeta) {
    heatmapSubMeta.textContent = `370 天 · 活跃 ${heatActiveDays} 天 · 合计 ${formatMetricVal(heatTotal, metric)} · 最长连续 ${kpis.longest_streak} 天 · 鼠标悬停开启聚光灯`;
  }
  heatmapEl.innerHTML = dailyEntries.length
    ? heatmapSvg(heat, {
        glowFilterId: 'dashHeatGlow',
        spotlightId: 'dashHeatmapSpotlight',
        spotlightRadius: 88,
        monthLabel: (m) => {
          const mo = Number(m.label.slice(5));
          return `${mo}月`;
        },
      })
    : heatmapSvg(
        { cells: [], weeks: 0, monthLabels: [], cell: cellSize, gap, width: 0, height: 0 },
        {},
      );
  bindHeatmapSpotlight(heatmapEl);

  const topTools = [...bucket.clients].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 6);
  const topModels = [...mergedBucketModels].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 6);
  const grandTokens = Math.max(1, bucket.total_tokens);
  const isLight = document.documentElement.dataset.theme === 'light';

  const mPanel = renderBdCol(`${prefix} TOP 模型分布`, 0, topModels, grandTokens, bucket.cost_usd, isLight, '暂无模型用量数据', (m) => [
    middleEllipsisModel(m.model, 34), m.model, m.provider, renderBrandIconHtml(m.model, { provider: m.provider, label: m.model, size: 20 }), displayColor(modelColor(m.model)), m.total_tokens, m.cost_usd,
  ]);
  const cPanel = renderBdCol(`${prefix} TOP AI 客户端分布`, 1, topTools, grandTokens, bucket.cost_usd, isLight, '暂无工具用量数据', (c) => [
    c.label, c.label, c.id, renderBrandIconHtml(c.id, { label: c.label, size: 20 }), displayColor(clientColor(c.id)), c.total_tokens, c.cost_usd,
  ]);
  breakdownEl.innerHTML = mPanel.html + cPanel.html;
  applyBarScales(breakdownEl);
  bindBdMeters(breakdownEl, [mPanel.meta, cPanel.meta]);

  if (limitsMeta) {
    const configuredCount = limits.filter((l) => l.has_credential).length;
    limitsMeta.textContent = `已接入 ${configuredCount} / ${limits.length} 家`;
  }
  const optInCardHtml =
    !dashPrefs.cs && !limits.some((l) => l.has_credential) && isTauriRuntime()
      ? `<div class="dash-limit-card" style="grid-column:1 / -1">`
        + `<div class="dash-limit-head"><span class="dash-limit-title">${renderIconHtml('lock', { size: 15 })}<span>已关闭本机额度读取</span></span>`
        + `<button id="btn-dash-enable-cred-scan" class="dash-mini-btn" type="button">允许读取本机额度</button></div>`
        + `<div class="dash-sub-meta">开启后只在自己电脑上读取配置查余额，绝不上传或保存任何账号密码。</div>`
        + `</div>`
      : '';
  if (!limits.length && !optInCardHtml) {
    limitsEl.innerHTML = '<div class="dash-sub-meta">暂无套餐额度数据，请点击右上角刷新或在主面板设置中配置凭据。</div>';
    return;
  }

  limitsEl.innerHTML = optInCardHtml + limits.map((provider) => renderLimitCard(provider)).join('');
  applyBarScales(limitsEl);
}

const BD_COLORS = ['#669df6', '#22c3a6', '#f08a24', '#8b6cff', '#f06a7b', '#eab308'];
type BdTip = [string, string, string, string];

function renderBdCol<T>(
  title: string, pIdx: number, list: readonly T[], grandTok: number, grandCost: number, isLight: boolean, empty: string,
  mapFn: (v: T) => [string, string, string, string, string, number, number],
): { html: string; meta: Record<number, BdTip> } {
  const meta: Record<number, BdTip> = {};
  if (!list.length) return { html: `<div class="dash-breakdown-col"><div class="bd-hd"><span class="dash-breakdown-title">${escapeXml(title)}</span></div><div class="dash-sub-meta">${escapeXml(empty)}</div></div>`, meta };
  const rows = list.map(mapFn);
  const maxV = Math.max(1, rows[0][5]);
  const used = new Set<string>();
  const topSum = rows.reduce((s, r) => s + r[5], 0);
  const restTok = Math.max(0, grandTok - topSum);
  const restPct = ((restTok / grandTok) * 100).toFixed(1);
  const hasRest = restTok > 0 && Number(restPct) >= 0.5;
  const denom = Math.max(1, hasRest ? grandTok : topSum);
  let segs = '';
  let listHtml = '';
  rows.forEach(([label, full, sub, icon, rawC, tok, cost], i) => {
    const c = used.has(rawC) ? (BD_COLORS.find((x) => !used.has(x)) ?? rawC) : rawC;
    used.add(c);
    const sr = tok / grandTok;
    const share = `${(sr * 100).toFixed(1)}%`;
    const tip = escapeXml(`${full} (${sub}) · ${formatExactTokens(tok)} 字数单位 · ${formatCost(cost)}`);
    meta[i] = [full, `${formatCompactTokens(tok)} · ${formatCost(cost)}`, share, c];
    segs += `<button type="button" class="bd-seg" data-i="${i}" style="--sw:${Math.max(0.5, (tok / denom) * 100).toFixed(2)};--sc:${escapeXml(c)}" title="${tip}" aria-label="${escapeXml(`${full} ${share}`)}"></button>`;
    listHtml += `<button type="button" class="dash-bd-row" data-i="${i}" title="${tip}"><span class="dash-bd-name"><i class="bd-pip" style="background:${escapeXml(c)}" aria-hidden="true"></i>${icon}<span>${escapeXml(label)}</span></span><span class="dash-bd-bar-bg"><span class="dash-bd-bar-fill" data-bar-w="${(tok / maxV).toFixed(4)}" data-color="${escapeXml(getUsageIntensityGradient(sr, isLight, tok, 'all'))}"></span></span><span class="dash-bd-val">${escapeXml(formatCompactTokens(tok))}</span><span class="dash-bd-cost">${escapeXml(formatCost(cost))}</span><span class="dash-bd-pct">${share}</span></button>`;
  });
  if (hasRest) {
    meta[-2] = ['其余项', formatCompactTokens(restTok), `${restPct}%`, 'var(--muted)'];
    segs += `<button type="button" class="bd-seg is-rest" data-i="-2" style="--sw:${Math.max(0.5, (restTok / denom) * 100).toFixed(2)}" title="其余项 · ${escapeXml(formatExactTokens(restTok))} (${restPct}%)" aria-label="其余项 ${restPct}%"></button>`;
  }
  return {
    meta,
    html: `<div class="dash-breakdown-col" data-p="${pIdx}"><div class="bd-hd"><span class="dash-breakdown-title">${escapeXml(title)}</span><div class="bd-sw" aria-live="polite"><p class="bd-sum"><b>${escapeXml(formatCompactTokens(grandTok))}</b><span>· ${escapeXml(formatCost(grandCost))}</span></p><p class="bd-si" aria-hidden="true"><i class="bd-dot"></i><span class="bd-tl"></span><b class="bd-tv"></b><em class="bd-tp"></em></p></div></div><div class="bd-bar" role="group" aria-label="${escapeXml(title)}分段图">${segs}</div><div class="bd-rows">${listHtml}</div></div>`,
  };
}

function bindBdMeters(root: HTMLElement, panels: readonly Record<number, BdTip>[]): void {
  const rm = isReducedMotion();
  for (const col of root.querySelectorAll<HTMLElement>('.dash-breakdown-col[data-p]')) {
    const meta = panels[Number(col.dataset.p)];
    const si = col.querySelector<HTMLElement>('.bd-si');
    if (!meta || !si || si.children.length < 4) continue;
    const [dot, tl, tv, tp] = Array.from(si.children) as HTMLElement[];
    const targets = col.querySelectorAll<HTMLElement>('[data-i]');
    let cur = -1;
    const show = (idx: number): void => {
      if (idx === cur) return;
      const was = cur; cur = idx;
      for (const el of targets) el.classList.toggle('is-on', Number(el.dataset.i) === idx);
      col.classList.toggle('is-hl', idx !== -1);
      const it = meta[idx];
      if (!it) return;
      dot.style.background = it[3]; tl.textContent = it[0]; tv.textContent = it[1]; tp.textContent = it[2];
      if (was !== -1 && !rm) { si.classList.remove('is-tick'); void si.offsetWidth; si.classList.add('is-tick'); }
    };
    const pick = (e: Event): number => Number(e.target instanceof Element ? e.target.closest<HTMLElement>('[data-i]')?.dataset.i ?? -1 : -1);
    const clear = (): void => { if (!col.contains(document.activeElement)) show(-1); };
    evOn(col, 'pointerover', (e) => { const idx = pick(e); if (idx !== -1) show(idx); });
    evOn(col, 'pointerleave', clear);
    evOn(col, 'focusin', (e) => { const idx = pick(e); if (idx !== -1) show(idx); });
    evOn(col, 'focusout', () => setTimeout(clear, 0));
    evOn(col, 'click', (e) => { const idx = pick(e); if (idx !== -1) show(idx); });
  }
}

function renderLimitCard(provider: LimitProviderStatus): string {
  const isUnavail = provider.status === 'unavailable' || Boolean(provider.unavailable_reason);
  const badgeText = isUnavail
    ? '暂不可查'
    : provider.status === 'ok'
      ? '实时'
      : provider.status === 'cached'
        ? '缓存'
        : provider.status === 'error'
          ? '异常'
          : '未接入';
  const badgeClass = isUnavail || provider.status === 'unconfigured' ? '' : provider.status;

  const limitHint = buildLimitCardErrorHint(provider);
  const fallbackMsg = isUnavail
    ? (provider.unavailable_reason || '这个渠道暂时查不到余额')
    : provider.has_credential ? '等待首次额度拉取' : '未检测到本地登录或手动凭据';
  const errParts = !isUnavail && provider.error_message
    ? extractErrorParts(provider.error_message)
    : { message: fallbackMsg, detail: null };
  const inlineRecoveryHtml = limitHint
    ? `<div class="dash-limit-err-box">`
      + `<div class="dash-limit-err-msg">${escapeXml(limitHint.title)}</div>`
      + `<div class="dash-limit-acts">`
      + `<button class="dash-mini-btn" type="button" data-limit-retry="${escapeXml(provider.id)}">重测额度</button>`
      + `<button class="dash-mini-btn" type="button" data-limit-mute="${escapeXml(provider.id)}">暂不提醒</button>`
      + `</div>`
      + (limitHint.detail ? `<details class="tech-details"><summary>技术详情</summary><pre>${escapeXml(limitHint.detail)}</pre></details>` : '')
      + `</div>`
    : '';
  const windowsHtml = provider.windows.length
    ? provider.windows
        .map((win) => {
          const pct = Math.max(0, Math.min(100, Math.round(win.remaining_percent)));
          const resetLabel = formatResetCountdown(win.reset_at_unix, win.reset_text || '—');
          const barColor = getQuotaRemainingGradient(pct, document.documentElement.dataset.theme === 'light');
          const extraParts: string[] = [];
          if (win.balance_text) extraParts.push(win.balance_text);
          if (win.burn_rate_per_hour != null && win.burn_rate_per_hour > 0) {
            extraParts.push(`燃烧 ${win.burn_rate_per_hour.toFixed(1)}%/h`);
            const eta = formatBurnEta(win.burn_rate_per_hour, win.remaining_percent, 72, false);
            if (eta) extraParts.push(eta);
          }
          const subRight = extraParts.length ? `${extraParts.join(' · ')} · ${resetLabel}` : resetLabel;
          return (
            `<div class="dash-limit-window">`
            + `<div class="dash-limit-win-row"><span>${escapeXml(win.label)}</span><strong>余 ${pct}%</strong></div>`
            + `<div class="dash-limit-bar"><div class="dash-limit-bar-fill" style="width:${pct}%;background:${escapeXml(barColor)}"></div></div>`
            + `<div class="dash-limit-win-row"><span>${escapeXml(subRight)}</span></div>`
            + `</div>`
          );
        })
        .join('') + (limitHint ? inlineRecoveryHtml : '')
    : limitHint
      ? inlineRecoveryHtml
      : `<div class="dash-sub-meta" title="${escapeXml(errParts.message)}">${escapeXml(errParts.message)}</div>`
        + (errParts.detail ? `<details class="tech-details"><summary>技术详情</summary><pre>${escapeXml(errParts.detail)}</pre></details>` : '');

  return (
    `<div class="dash-limit-card">`
    + `<div class="dash-limit-head">`
    + `<span class="dash-limit-title" title="${escapeXml(provider.label)}">${renderBrandIconHtml(provider.id, { label: provider.label, size: 20 })}<span>${escapeXml(provider.label)}</span>${provider.plan_label ? `<small class="dash-sub-meta">${escapeXml(provider.plan_label)}</small>` : ''}</span>`
    + `<span class="dash-limit-badge ${badgeClass}">${badgeText}</span>`
    + `</div>`
    + windowsHtml
    + `</div>`
  );
}

let spotlightCleanup: (() => void) | null = null;
export function disposeOverview(): void {
  spotlightCleanup?.();
  spotlightCleanup = null;
}

function bindHeatmapSpotlight(wrap: HTMLElement): void {
  disposeOverview();
  const svg = wrap.querySelector('.dash-heatmap');
  if (!(svg instanceof SVGSVGElement)) return;
  const gradient = svg.querySelector('#dashHeatmapSpotlightGradient');

  let frame = 0;
  let visible = false;
  let activeCell: Element | null = null;
  const target = { x: -200, y: -200 };
  const current = { x: -200, y: -200 };

  const setSpotlight = (x: number, y: number): void => {
    setAttr(gradient, 'cx', String(Math.round(x * 10) / 10));
    setAttr(gradient, 'cy', String(Math.round(y * 10) / 10));
  };

  const schedule = (): void => {
    if (frame || !gradient) return;
    if (isReducedMotion()) {
      current.x = target.x;
      current.y = target.y;
      setSpotlight(current.x, current.y);
      return;
    }
    frame = window.requestAnimationFrame(() => {
      frame = 0;
      const dx = target.x - current.x;
      const dy = target.y - current.y;
      if (Math.abs(dx) < 0.12 && Math.abs(dy) < 0.12) {
        current.x = target.x;
        current.y = target.y;
      } else {
        current.x += dx * 0.32;
        current.y += dy * 0.32;
        schedule();
      }
      setSpotlight(current.x, current.y);
    });
  };

  const onMove = (ev: MouseEvent): void => {
    const rect = svg.getBoundingClientRect();
    const view = svg.viewBox.baseVal;
    const x = view.x + ((ev.clientX - rect.left) * view.width) / Math.max(1, rect.width);
    const y = view.y + ((ev.clientY - rect.top) * view.height) / Math.max(1, rect.height);
    target.x = x;
    target.y = y;
    if (!visible) {
      visible = true;
      current.x = x;
      current.y = y;
      setSpotlight(x, y);
    } else {
      schedule();
    }

    const hit = ev.target instanceof Element ? ev.target.closest('.heat[data-d]') : null;
    if (!hit) {
      activeCell?.removeAttribute('data-active');
      activeCell = null;
      hideTooltip();
      return;
    }
    if (activeCell !== hit) {
      activeCell?.removeAttribute('data-active');
      activeCell = hit;
      setAttr(activeCell, 'data-active', 'true');
    }
    const date = hit.getAttribute('data-d') ?? '';
    showHeatTooltip(date, state.dm.get(date), ev);
  };

  const onLeave = (): void => {
    if (frame) window.cancelAnimationFrame(frame);
    frame = 0;
    visible = false;
    target.x = -200;
    target.y = -200;
    current.x = -200;
    current.y = -200;
    setSpotlight(-200, -200);
    activeCell?.removeAttribute('data-active');
    activeCell = null;
    hideTooltip();
  };

  evOn(svg, 'mousemove', onMove);
  evOn(svg, 'mouseleave', onLeave);
  spotlightCleanup = () => {
    if (frame) window.cancelAnimationFrame(frame);
    svg.removeEventListener('mousemove', onMove);
    svg.removeEventListener('mouseleave', onLeave);
  };
}

export function bindOverviewEvents(): void {
  const errorBar = byId('dashErrorBar') ?? byId('dashWarningBanner');
  evOn(errorBar, 'click', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    if (target.closest('[data-dismiss-fallback]')) {
      dashPrefs.dn = state.sn.scan_fallback_note?.trim() ?? '';
      updateHeaderStatus();
      return;
    }
    const actionBtn = target.closest<HTMLElement>('[data-recover-action]');
    const kind = actionBtn?.dataset.recoverAction as RecoveryActionKind | undefined;
    if (kind) void runRecoveryAction(kind, actionBtn ?? undefined);
  });

  evOn(byId('dashLimitsGrid'), 'click', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    const enableBtn = target.closest<HTMLElement>('#btn-dash-enable-cred-scan');
    if (enableBtn) {
      runBtnTask(enableBtn, '开启失败', async () => {
        await ipc.updateMonitorConfig({ allow_third_party_cred_scan: true });
        dashPrefs.cs = true;
        state.sn = { ...state.sn, limits: await ipc.refreshLimits(null) };
        showToast('已授权并完成本机 AI 客户端额度刷新');
        hooks.renderAll();
      });
      return;
    }
    const retryBtn = target.closest<HTMLElement>('[data-limit-retry]');
    if (retryBtn?.dataset.limitRetry) {
      const pid = retryBtn.dataset.limitRetry;
      runBtnTask(retryBtn, '重测失败', async () => {
        state.sn = { ...state.sn, limits: await ipc.refreshLimits(pid) };
        showToast('已重测该套餐额度');
        hooks.renderAll();
      });
      return;
    }
    const muteBtn = target.closest<HTMLElement>('[data-limit-mute]');
    if (muteBtn?.dataset.limitMute) {
      const pid = muteBtn.dataset.limitMute;
      runBtnTask(muteBtn, '操作失败', async () => {
        state.sn = await ipc.muteLimitProvider(pid, true);
        showToast('已暂不提醒该渠道额度超时');
        hooks.renderAll();
      });
    }
  });

  bindSeg('overviewPeriod', (btn) => {
    const p = btn.dataset.period;
    if (!isUsagePeriod(p) || state.op === p) return undefined;
    state.op = p;
    renderOverview();
    return p;
  }, 'period');

  bindSeg('heatmapMetric', (btn) => {
    const val = btn.dataset.val === 'tokens' ? 'tokens' : 'cost';
    if (state.hm === val) return undefined;
    state.hm = val;
    renderOverview();
    return val;
  }, 'val');
}

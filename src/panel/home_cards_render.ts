/* Lucian UX/UI Prompt #472 · MIT License (c) 2026 Seokwoooo · https://lucianlabs.dev/uxui-prompt/ */
import {
  computePeriodComparison,
  computeToolTokenSplit,
  formatDeltaBadgeText,
  resolveUsageViewState,
} from '../shared/analytics.ts';
import {
  classifyActionableError,
  isTauriRuntime,
  type RecoveryActionKind,
} from '../shared/ipc.ts';
import { animateRollingText } from '../shared/ui_moments.ts';
import {
  byId,
  domEl as mk,
  evOn,
  formatCompactTokens,
  formatMoneyFromUsd,
  formatReadableMoneyFromUsd,
  getRateHeatColor,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
  localTodayKey,
  setAttr,
  togglePressed,
} from '../shared/format.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { buildHeatmapModel, formatHeroTokens, resolveHeroRateDisplay } from './logic.ts';
import {
  buttonById,
  mkBtn,
  mkBusyBtn,
  quotaStore,
  renderTechErrorBox,
  routerCtrl,
  selectById,
  settingsCtrl,
  setTxt,
  uiStore,
  type PanelCtx,
} from './ctx.ts';

export interface HomeCardsRendererDeps {
  isMonitorHydrated: () => boolean;
  triggerForceScan: () => void;
  executeRecoveryAction: (kind: RecoveryActionKind, providerId?: string) => Promise<void>;
}

export interface HomeCardsRenderer {
  renderHeatmap: () => void;
  renderMonitorStatusBar: () => void;
  syncCurrencyToggle: () => void;
  renderOverviewCard: () => void;
  renderClientsCard: () => void;
}

export function createHomeCardsRenderer(
  ctx: PanelCtx,
  deps: HomeCardsRendererDeps,
): HomeCardsRenderer {
  const { heroTokens, s } = ctx;
  const heatmapWrap = byId('heatmap-wrap');
  const heatmapTip = byId('heatmap-tip');
  const selCurrency = selectById('sel-currency');
  let expandedClientId: string | null = null;

  const renderHeatmap = () => {
    if (!heatmapWrap) return;
    const monSnap = quotaStore.getSnap();
    const cols = 22;
    const cell = 12;
    const gap = 3;
    const pitch = cell + gap;
    const width = cols * cell + (cols - 1) * gap;
    const gridH = 7 * cell + 6 * gap;
    const totalH = gridH + 17;
    const source = monSnap.daily_history.length > 0 ? monSnap.daily_history : (s.tok?.heatmap ?? []);
    const today = monSnap.periods.today;
    const model = buildHeatmapModel(source, cols, {
      date: localTodayKey(),
      tokens: today?.total_tokens ?? 0,
      costUsd: today?.cost_usd ?? 0,
      calls: today?.message_count ?? 0,
    });
    if (heatmapTip) heatmapTip.hidden = true;
    setTxt('heatmap-meta', model.activeDays > 0 ? `近 22 周 · ${model.activeDays} 天活跃` : '近 22 周 · 暂无活跃');

    const rects = model.cells
      .map(
        (c) =>
          `<rect class="heat lvl-${c.level}" x="${c.col * pitch}" y="${c.row * pitch}" width="${cell}" height="${cell}" rx="2.5" data-date="${c.date}" data-tok="${c.tokens}" data-cost="${c.costUsd}" data-calls="${c.calls}"></rect>`,
      )
      .join('');
    const labels = model.months
      .map((m) => `<text class="heat-month" x="${m.col * pitch}" y="${gridH + 14}">${m.label}</text>`)
      .join('');
    const defs =
      '<defs><filter id="homeHeatGlow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="2.2" result="blur"/><feMerge><feMergeNode in="blur"/><feMergeNode in="SourceGraphic"/></feMerge></filter></defs>';
    heatmapWrap.innerHTML = `<svg class="heatmap-svg" viewBox="0 0 ${width} ${totalH}" aria-label="22 周活跃热力图">${defs}${rects}${labels}</svg>`;
  };

  evOn(heatmapWrap, 'pointermove', (ev) => {
    if (!heatmapTip) return;
    const target = ev.target;
    if (!(target instanceof SVGElement) || !target.classList.contains('heat')) {
      heatmapTip.hidden = true;
      return;
    }
    const monSnap = quotaStore.getSnap();
    const curCur = quotaStore.getCurrency();
    const date = target.dataset.date ?? '';
    const tok = Number(target.dataset.tok || 0);
    const cost = Number(target.dataset.cost || 0);
    const calls = Number(target.dataset.calls || 0);
    const moneyText = cost > 0 ? ` · ${formatMoneyFromUsd(cost, curCur, monSnap.usd_to_cny)}` : '';
    heatmapTip.textContent =
      tok > 0 || calls > 0 || cost > 0 ? `${date} · ${formatCompactTokens(tok)} 字数${moneyText} · ${calls}次` : `${date} · 无用量`;
    heatmapTip.hidden = false;
    const { offsetWidth: w, offsetHeight: h } = heatmapTip;
    const x = Math.max(10, Math.min(window.innerWidth - w - 10, ev.clientX - w / 2));
    const y = ev.clientY > h + 18 ? ev.clientY - h - 8 : Math.max(8, Math.min(ev.clientY + 12, window.innerHeight - h - 8));
    heatmapTip.style.left = `${x}px`;
    heatmapTip.style.top = `${y}px`;
  });
  evOn(heatmapWrap, 'pointerleave', () => {
    if (heatmapTip) heatmapTip.hidden = true;
  });

  const renderMonitorStatusBar = () => {
    const currentMonitor = quotaStore.getSnap();
    const bar = byId('monitor-status-bar');
    const retryBtn = buttonById('btn-monitor-retry');
    const actEl = byId('monitor-status-actions');
    const refreshBtn = buttonById('btn-refresh-monitor');
    const scanBadge = byId('title-scan-indicator');
    if (refreshBtn) refreshBtn.classList.toggle('is-refreshing', currentMonitor.loading);
    if (scanBadge) {
      scanBadge.hidden = !currentMonitor.loading;
      scanBadge.title = currentMonitor.tokscale_available
        ? '正在后台扫描本机 AI 工具与套餐额度…'
        : '正在自动下载并校验全机 AI 扫描引擎，完成后立即开扫…';
    }
    if (!bar) return;
    if (uiStore.getView() === 'webquota') {
      bar.hidden = true;
      return;
    }

    if (!isTauriRuntime()) {
      if (actEl) { actEl.replaceChildren(); actEl.hidden = true; }
      bar.hidden = false;
      bar.className = 'monitor-status-bar';
      setTxt('monitor-status-text', '静态浏览器预览模式（连接桌面内核后显示本机实扫数据）');
      if (retryBtn) retryBtn.hidden = true;
      return;
    }
    if (currentMonitor.loading) {
      if (!currentMonitor.last_error) {
        bar.hidden = true;
        bar.className = 'monitor-status-bar';
        if (actEl) { actEl.replaceChildren(); actEl.hidden = true; }
        if (retryBtn) retryBtn.hidden = true;
      }
      return;
    }
    if (actEl) { actEl.replaceChildren(); actEl.hidden = true; }
    const hasCachedTotals = Boolean(currentMonitor.periods?.today?.total_tokens || currentMonitor.daily_history?.length);
    const engineMissingAfterBoot = deps.isMonitorHydrated() && !currentMonitor.tokscale_available && !hasCachedTotals;
    if (currentMonitor.last_error || engineMissingAfterBoot) {
      bar.hidden = false;
      bar.className = 'monitor-status-bar is-offline';
      const txtEl = byId('monitor-status-text');
      if (currentMonitor.last_error) {
        const hint = classifyActionableError(currentMonitor.last_error, 'scan');
        if (txtEl) renderTechErrorBox(txtEl, hint.title, hint.detail);
        if (actEl && hint.actions.length > 0) {
          actEl.hidden = false;
          for (const act of hint.actions) {
            actEl.append(mkBusyBtn(act.label, Boolean(act.primary), () => deps.executeRecoveryAction(act.kind), actEl));
          }
        }
        if (retryBtn) retryBtn.hidden = true;
      } else {
        if (txtEl) txtEl.textContent = '本机 AI 扫描引擎尚未就绪，请点击右侧重试';
        if (retryBtn) retryBtn.hidden = false;
      }
      return;
    }
    if (currentMonitor.scan_fallback_note) {
      bar.hidden = false;
      bar.className = 'monitor-status-bar is-fallback-note';
      setTxt('monitor-status-text', currentMonitor.scan_fallback_note);
      if (retryBtn) retryBtn.hidden = true;
      return;
    }
    bar.hidden = true;
  };

  const syncCurrencyToggle = () => {
    const curCur = quotaStore.getCurrency();
    const wrap = byId('btn-toggle-currency');
    if (wrap) {
      wrap.querySelectorAll<HTMLButtonElement>('[data-currency]').forEach((btn) => {
        const on = btn.dataset.currency === curCur;
        btn.classList.toggle('active', on);
        setAttr(btn, 'aria-pressed', String(on));
      });
    }
    if (selCurrency) selCurrency.value = curCur;
  };

  const renderOverviewCard = () => {
    const monSnap = quotaStore.getSnap();
    const curPer = quotaStore.getPeriod();
    const curCur = quotaStore.getCurrency();
    const viewState = resolveUsageViewState(monSnap, curPer);
    const stats = monSnap.periods[curPer] ?? monSnap.periods.today;
    const mcpScope = s.tok?.today;
    const totalTokens =
      viewState.kind === 'ready' || viewState.kind === 'error_with_snapshot' || viewState.kind === 'loading'
        ? (stats.total_tokens > 0 ? stats.total_tokens : (curPer === 'today' ? (mcpScope?.total_tokens ?? 0) : 0))
        : 0;
    const savedTokens = monSnap.kpis.axon_saved_tokens || (mcpScope?.saved_tokens ?? 0);
    const mcpCalls = monSnap.kpis.axon_calls || (mcpScope?.call_count ?? 0);
    const todayStats = monSnap.periods.today;
    const cmp = computePeriodComparison(
      monSnap.daily_history,
      curPer,
      todayStats?.total_tokens ?? 0,
      todayStats?.cost_usd ?? 0,
      localTodayKey(),
    );
    const rateInfo = resolveHeroRateDisplay({
      snapshotRate: s.tok?.rate_tok_per_min ?? 0,
      snapshotAtMs: s.tokAtMs,
      livePulseRate: s.livePulseRate,
      livePulseAtMs: s.livePulseAtMs,
      nowMs: Date.now(),
      period: curPer,
      totalTokens,
      activeDays: cmp.activeDays,
    });

    const refreshBtn = buttonById('btn-refresh-monitor');
    if (refreshBtn) refreshBtn.disabled = monSnap.loading;

    const mainRow = byId('overview-main-row');
    const subMeta = byId('hero-sub-meta');
    const emptyBox = byId('overview-empty-state');
    const snapTimeEl = byId('hero-snapshot-time');

    if (snapTimeEl) {
      snapTimeEl.replaceChildren();
      if (viewState.kind === 'error_with_snapshot') {
        snapTimeEl.hidden = false;
        snapTimeEl.className = 'hero-snapshot-time is-stale';
        const d = new Date(viewState.lastScanMs);
        const stamp = viewState.lastScanMs > 0
          ? `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`
          : '上次快照';
        snapTimeEl.append(mk('span', undefined, `上次采集于 ${stamp} · 本次刷新失败`));
        const rescanBtn = mkBtn('mini-link', '重新扫描');
        evOn(rescanBtn, 'click', () => deps.triggerForceScan());
        snapTimeEl.append(rescanBtn);
      } else if (viewState.kind === 'loading' && viewState.hasSnapshot) {
        snapTimeEl.hidden = false;
        snapTimeEl.className = 'hero-snapshot-time is-updating';
        snapTimeEl.textContent = '数据更新中…';
      } else {
        snapTimeEl.hidden = true;
      }
    }

    const showEmptyOnly =
      viewState.kind === 'uncollected' ||
      viewState.kind === 'error_no_snapshot' ||
      (viewState.kind === 'loading' && !viewState.hasSnapshot);

    if (mainRow) mainRow.hidden = showEmptyOnly;
    if (subMeta) subMeta.hidden = showEmptyOnly;

    if (emptyBox) {
      emptyBox.replaceChildren();
      emptyBox.hidden = !showEmptyOnly;
      if (viewState.kind === 'uncollected') {
        emptyBox.append(mk('span', 'overview-empty-msg', '尚未采集本机 AI 用量，首次扫描后将展示各应用用量与费用'));
        const scanBtn = mkBtn('ctrl-btn ctrl-accent', '立即扫描');
        evOn(scanBtn, 'click', () => deps.triggerForceScan());
        emptyBox.append(scanBtn);
      } else if (viewState.kind === 'loading' && !viewState.hasSnapshot) {
        emptyBox.append(mk('span', 'overview-empty-msg', '正在扫描本机 AI 工具与历史记录…'), mk('div', 'skeleton-line'));
      } else if (viewState.kind === 'error_no_snapshot') {
        const hint = classifyActionableError(monSnap.last_error ?? '', 'scan');
        emptyBox.append(mk('span', 'overview-empty-msg', hint.title || '暂时无法读取用量，且无历史快照'));
        const acts = mk('div', 'ctrl-actions');
        const retryBtn = mkBtn('ctrl-btn ctrl-accent', '重试');
        evOn(retryBtn, 'click', () => deps.triggerForceScan());
        const detailBtn = mkBtn('mini-link', '查看详情');
        evOn(detailBtn, 'click', () => settingsCtrl.openSetGroup('monitor'));
        acts.append(retryBtn, detailBtn);
        emptyBox.append(acts);
      }
    }

    if (!showEmptyOnly) {
      const heroText = formatHeroTokens(totalTokens);
      animateRollingText(heroTokens, heroText);
      heroTokens.title = `${heroText} Tokens`;
      heroTokens.classList.toggle('is-long', heroText.length >= 10 && heroText.length < 13);
      heroTokens.classList.toggle('is-xl', heroText.length >= 13);
      animateRollingText(byId('hero-cost'), formatReadableMoneyFromUsd(stats.cost_usd, curCur, monSnap.usd_to_cny));

      const deltaBtn = buttonById('hero-delta-badge');
      if (deltaBtn) {
        if (curPer === 'all') {
          deltaBtn.hidden = cmp.activeDays <= 0;
          deltaBtn.className = 'delta-badge is-neutral';
          deltaBtn.textContent = `日均 ${formatCompactTokens(cmp.dailyAvgTokens)}`;
          deltaBtn.title = `全量日均 ${formatMoneyFromUsd(cmp.dailyAvgCostUsd, curCur, monSnap.usd_to_cny)} · 点击进入趋势对比`;
        } else {
          const badge = formatDeltaBadgeText(cmp.deltaPercent, cmp.previousLabel);
          deltaBtn.hidden = !badge.text;
          deltaBtn.className = `delta-badge is-${badge.direction}`;
          deltaBtn.textContent = badge.text;
          deltaBtn.title = `${cmp.previousLabel}：${formatCompactTokens(cmp.previousTokens)} (${formatMoneyFromUsd(cmp.previousCostUsd, curCur, monSnap.usd_to_cny)}) · 点击查看详细对比`;
        }
      }
      const rateSourceText = monSnap.rate_source === 'live' ? '实时汇率' : monSnap.rate_source === 'cached' ? '缓存汇率' : '参考汇率';
      setTxt('hero-rate-badge', curCur === 'CNY' ? `${rateSourceText} 1$=${monSnap.usd_to_cny.toFixed(2)}¥` : 'USD 计价');
      const isLight = document.documentElement.dataset.theme === 'light';
      setTxt('hero-rate-label', rateInfo.label);
      const heroRateEl = byId('hero-rate');
      if (heroRateEl) {
        heroRateEl.textContent = rateInfo.text;
        heroRateEl.title = rateInfo.title;
        heroRateEl.style.color =
          rateInfo.mode === 'live'
            ? getRateHeatColor(rateInfo.liveRate, isLight)
            : rateInfo.mode === 'idle'
              ? 'var(--muted)'
              : '';
      }
      const savedBadge = byId('etag-saved-badge');
      if (savedBadge) {
        savedBadge.hidden = savedTokens <= 0;
        savedBadge.textContent = savedTokens > 0 ? `${formatCompactTokens(savedTokens)} 字数` : '';
        savedBadge.title = savedTokens > 0 ? `智枢帮你省了 ${formatCompactTokens(savedTokens)} 字数` : '';
      }

      const hitPct = Math.round(Math.max(0, Math.min(1, stats.cache_hit_ratio)) * 100);
      setTxt(
        'hero-sub-meta',
        viewState.kind === 'empty_zero'
          ? `${getUsagePeriodLabel(curPer)} · 已完成采集，本周期暂无调用 · 可切换周期查看`
          : `${getUsagePeriodLabel(curPer)} · ${stats.message_count} 次调用 · 缓存命中 ${hitPct}% · 智枢 ${mcpCalls} 次`,
      );
    }

    const tr = byId('title-rate');
    if (tr) {
      tr.hidden = rateInfo.liveRate <= 0;
      tr.textContent = `${formatCompactTokens(rateInfo.liveRate)}/分`;
      tr.style.color =
        rateInfo.liveRate > 0
          ? getRateHeatColor(rateInfo.liveRate, document.documentElement.dataset.theme === 'light')
          : '';
    }

    syncCurrencyToggle();
    togglePressed(document, '.period-pill[data-period]', (btn) => btn.dataset.period === curPer);
  };

  const renderClientsCard = () => {
    const monSnap = quotaStore.getSnap();
    const curPer = quotaStore.getPeriod();
    const curCur = quotaStore.getCurrency();
    const chipsWrap = byId('local-runtimes-chips');
    if (chipsWrap) {
      chipsWrap.replaceChildren();
      for (const rt of monSnap.local_runtimes) {
        const chip = mk('span', `runtime-chip${rt.running ? '' : ' off'}`, `${rt.label}${rt.running ? ` (${rt.loaded_models.length})` : ''}`);
        chip.title = rt.running ? `运行中模型：${rt.loaded_models.join(', ') || '已就绪'}` : `${rt.label} 未运行`;
        chipsWrap.append(chip);
      }
    }

    const list = byId('clients-list');
    if (!list) return;
    list.replaceChildren();

    if (monSnap.loading && monSnap.periods[curPer].clients.length === 0) {
      setTxt('clients-meta', '扫描中…');
      list.append(mk('div', 'skeleton-line'), mk('div', 'skeleton-line'));
      return;
    }

    const stats = monSnap.periods[curPer] ?? monSnap.periods.today;
    const clients = stats.clients;
    setTxt('clients-meta', `${clients.length} 个工具 · ${stats.models.length} 模型`);

    if (clients.length === 0) {
      const empty = mk('div', 'empty-card');
      empty.append(mk('span', undefined, '当前周期暂无 AI 工具调用记录'));
      const actions = mk('div', 'ctrl-actions');
      const scanBtn = mkBtn('ctrl-btn ctrl-accent', '立即扫描');
      evOn(scanBtn, 'click', () => deps.triggerForceScan());
      actions.append(scanBtn);
      empty.append(actions);
      list.append(empty);
      return;
    }

    const totalTok = Math.max(1, stats.total_tokens);
    const maxClientTok = Math.max(1, ...clients.map((c) => c.total_tokens));

    // Lucian #472 Hover-Swell Segmented Breakdown Meter
    const meterWrap = mk('div', 'cli-meter');
    const meterInfo = mk('div', 'cli-meter-info');
    const defaultMeterTxt = clients.length > 1 ? `共 ${clients.length} 款工具占比 · 悬停查看` : `${clients[0].label || getVendorLabel(clients[0].id)} · 100%`;
    meterInfo.textContent = defaultMeterTxt;
    const meterBar = mk('div', 'cli-meter-bar');
    setAttr(meterBar, 'aria-hidden', 'true');
    const segEls: HTMLElement[] = [];
    const rowEls: HTMLElement[] = [];
    const setMeterHighlight = (activeIdx: number) => {
      meterWrap.classList.toggle('is-hl', activeIdx >= 0);
      segEls.forEach((sg, k) => sg.classList.toggle('is-on', k === activeIdx));
      rowEls.forEach((rw, k) => rw.classList.toggle('is-meter-on', k === activeIdx));
      if (activeIdx < 0 || !clients[activeIdx]) {
        meterInfo.textContent = defaultMeterTxt;
        meterInfo.classList.remove('is-active');
        return;
      }
      const c = clients[activeIdx];
      const share = Math.round((c.total_tokens / totalTok) * 100);
      meterInfo.textContent = `${c.label || getVendorLabel(c.id)} · ${formatCompactTokens(c.total_tokens)} · ${formatReadableMoneyFromUsd(c.cost_usd, curCur, monSnap.usd_to_cny)} · ${share}%`;
      meterInfo.classList.add('is-active');
    };
    clients.forEach((c, idx) => {
      const seg = mk('span', 'cli-meter-seg');
      const pctRaw = (c.total_tokens / totalTok) * 100;
      seg.style.flexGrow = String(Math.max(2, pctRaw));
      seg.style.setProperty('--seg-c', getVendorColor(c.id));
      evOn(seg, 'pointerenter', () => setMeterHighlight(idx));
      segEls.push(seg);
      meterBar.append(seg);
    });
    evOn(meterBar, 'pointerleave', () => setMeterHighlight(-1));
    meterWrap.append(meterBar, meterInfo);
    list.append(meterWrap);

    clients.forEach((client, idx) => {
      const isExp = expandedClientId === client.id;
      const color = getVendorColor(client.id);
      const row = mk('div', `bd-row${isExp ? ' expanded' : ''}`);
      rowEls.push(row);
      evOn(row, 'pointerenter', () => setMeterHighlight(idx));
      evOn(row, 'pointerleave', () => setMeterHighlight(-1));
      const head = mk('div', 'bd-head');
      const left = mk('div', 'bd-name');
      const icon = createBrandIconElement(client.id, { label: client.label, size: 20 });
      const labelEl = mk('span', 'bd-title', client.label || getVendorLabel(client.id));
      labelEl.title = `${client.label} (${client.id}) · 来源: ${client.source}`;
      left.append(icon, labelEl);
      if (client.models.length > 0) left.append(mk('span', 'bd-raw', `${client.models.length}模型`));

      const pct = Math.round((client.total_tokens / totalTok) * 100);
      const metrics = mk('div', 'bd-metrics');
      metrics.append(
        mk('span', 'bd-val', formatCompactTokens(client.total_tokens)),
        mk('span', 'bd-sub', `${formatReadableMoneyFromUsd(client.cost_usd, curCur, monSnap.usd_to_cny)} · ${pct}%`),
      );
      head.append(left, metrics);

      const bar = mk('div', 'bar');
      const fill = mk('div', 'bar-fill');
      fill.style.setProperty('--bar-scale', String(Math.max(0.03, client.total_tokens / maxClientTok)));
      fill.style.background = getUsageIntensityGradient(
        client.total_tokens / totalTok,
        document.documentElement.dataset.theme === 'light',
        client.total_tokens,
        curPer,
      );
      bar.append(fill);

      const acc = mk('div', 'row-accordion');
      const inner = mk('div', 'row-accordion-inner');
      const content = mk('div', 'acc-content');

      if (isExp) {
        routerCtrl.withAnalytics(({ appendTokenSplitRail, renderModelSubRows }) => {
          if (!content.isConnected) return;
          content.replaceChildren();
          appendTokenSplitRail(content, color, computeToolTokenSplit(client));
          renderModelSubRows(
            content,
            client.models,
            quotaStore.getCurrency(),
            quotaStore.getSnap().usd_to_cny,
            8,
            (model) =>
              `${model.provider} / ${model.model} | 输入 ${formatHeroTokens(model.input_tokens)} · 输出 ${formatHeroTokens(model.output_tokens)} · 缓存 ${formatHeroTokens(model.cache_read_tokens)}`,
            true,
          );
        });
      }

      inner.append(content);
      acc.append(inner);
      row.append(head, bar, acc);
      evOn(row, 'click', () => {
        expandedClientId = expandedClientId === client.id ? null : client.id;
        renderClientsCard();
      });
      list.append(row);
    });
  };

  return { renderHeatmap, renderMonitorStatusBar, syncCurrencyToggle, renderOverviewCard, renderClientsCard };
}

import { computeCacheHitRate, formatWorkspaceProjectName, middleEllipsisModel } from '../shared/analytics.ts';
import { renderBrandIconHtml } from '../shared/brand_icons.ts';
import {
  byId,
  domEl,
  evOn,
  filterListItems,
  formatCompactTokens,
  formatExactTokens,
  getUsageIntensityGradient,
  getUsagePeriodLabel,
  getVendorColor,
  getVendorLabel,
  setAttr,
} from '../shared/format.ts';
import type { ProjectUsageItem } from '../shared/ipc.ts';
import { displayColor, escapeXml, mergeModelUsageItems } from './charts.ts';
import { applyBarScales, bindSeg, formatCost, hooks, isClientSort, isProjectSort, isUsagePeriod, SOURCE_TEXT, state } from './ctx.ts';

export function renderClients(): void {
  const runtimesBar = byId('localRuntimesBar');
  const tbody = byId('clientsTableBody');
  if (!runtimesBar || !tbody) return;

  const { local_runtimes, periods } = state.sn;
  runtimesBar.innerHTML = local_runtimes.length
    ? local_runtimes
        .map((rt) => {
          const models = rt.loaded_models.length ? ` · 已加载：${rt.loaded_models.join(', ')}` : '';
          return (
            `<span class="runtime-chip" title="${escapeXml(`${rt.label}${models}`)}">`
            + `<span class="runtime-dot${rt.running ? ' running' : ''}"></span>`
            + `<span>${escapeXml(rt.label)} (${rt.running ? '运行中' : '未运行'}${rt.loaded_models.length ? ` · ${rt.loaded_models.length} 模型` : ''})</span>`
            + `</span>`
          );
        })
        .join('')
    : '<span class="dash-sub-meta">未检测到本地推理服务 (Ollama / LM Studio)</span>';

  const periodStats = periods[state.cp];
  const filteredClients = filterListItems(periodStats.clients, state.cq, (c) => {
    const modelText = c.models.map((m) => `${m.model} ${m.provider}`).join(' ');
    return `${c.id} ${c.label} ${c.source} ${modelText}`;
  });

  const sortedClients = [...filteredClients].sort((a, b) => {
    if (state.cs === 'cost') return b.cost_usd - a.cost_usd;
    if (state.cs === 'calls') return b.message_count - a.message_count;
    if (state.cs === 'speed') {
      const sa = a.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
      const sb = b.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
      return sa - sb;
    }
    return b.total_tokens - a.total_tokens;
  });

  if (!sortedClients.length) {
    tbody.innerHTML = `<tr><td colspan="9" class="dash-sub-meta" style="text-align:center;padding:22px;">${
      state.cq ? '未找到匹配的工具或模型' : `${getUsagePeriodLabel(state.cp)}暂无记录`
    }</td></tr>`;
    return;
  }

  const rowsHtml: string[] = [];
  for (const client of sortedClients) {
    const speedText = client.ms_per_1k_tokens != null ? `${Math.round(client.ms_per_1k_tokens)} ms/1k` : '—';
    rowsHtml.push(
      `<tr class="client-group-row">`
      + `<td title="${escapeXml(`${client.label} (${client.id})`)}"><span class="ellipsis-cell">${renderBrandIconHtml(client.id, { label: client.label, size: 20 })}<span>${escapeXml(client.label)}</span></span></td>`
      + `<td>${escapeXml(SOURCE_TEXT[client.source] ?? client.source)}</td>`
      + `<td class="num">${escapeXml(formatCompactTokens(client.input_tokens))}</td>`
      + `<td class="num">${escapeXml(formatCompactTokens(client.output_tokens))}</td>`
      + `<td class="num">${escapeXml(formatCompactTokens(client.cache_read_tokens))}</td>`
      + `<td class="num" title="${escapeXml(formatExactTokens(client.total_tokens))}">${escapeXml(formatCompactTokens(client.total_tokens))}</td>`
      + `<td class="num">${escapeXml(formatExactTokens(client.message_count))}</td>`
      + `<td class="num">${escapeXml(speedText)}</td>`
      + `<td class="num">${escapeXml(formatCost(client.cost_usd))}</td>`
      + `</tr>`,
    );

    const mergedClientModels = mergeModelUsageItems(client.models);
    const matchingModels = filterListItems(mergedClientModels, state.cq, (m) => `${m.model} ${m.provider} ${client.label}`);
    const modelsToShow = matchingModels.length > 0 ? matchingModels : mergedClientModels;
    const sortedModels = [...modelsToShow].sort((a, b) => {
      if (state.cs === 'cost') return b.cost_usd - a.cost_usd;
      if (state.cs === 'calls') return b.message_count - a.message_count;
      if (state.cs === 'speed') {
        const sa = a.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
        const sb = b.ms_per_1k_tokens ?? Number.POSITIVE_INFINITY;
        return sa - sb;
      }
      return b.total_tokens - a.total_tokens;
    });

    for (const m of sortedModels) {
      const mSpeed = m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)} ms/1k` : '—';
      rowsHtml.push(
        `<tr class="model-sub-row">`
        + `<td title="${escapeXml(`${m.model} · ${m.provider}`)}"><span class="ellipsis-cell">${renderBrandIconHtml(m.model, { provider: m.provider, label: m.model, size: 16 })}<span>${escapeXml(middleEllipsisModel(m.model, 34))}</span></span></td>`
        + `<td>${escapeXml(m.provider)}</td>`
        + `<td class="num">${escapeXml(formatCompactTokens(m.input_tokens))}</td>`
        + `<td class="num">${escapeXml(formatCompactTokens(m.output_tokens))}</td>`
        + `<td class="num">${escapeXml(formatCompactTokens(m.cache_read_tokens))}</td>`
        + `<td class="num" title="${escapeXml(formatExactTokens(m.total_tokens))}">${escapeXml(formatCompactTokens(m.total_tokens))}</td>`
        + `<td class="num">${escapeXml(formatExactTokens(m.message_count))}</td>`
        + `<td class="num">${escapeXml(mSpeed)}</td>`
        + `<td class="num">${escapeXml(formatCost(m.cost_usd))}</td>`
        + `</tr>`,
      );
    }
  }

  tbody.innerHTML = rowsHtml.join('');
  applyBarScales(tbody);
}

function projectCacheHitRate(project: ProjectUsageItem): number {
  return computeCacheHitRate(project);
}

function projectGradientSegments(project: ProjectUsageItem): Array<{ id: string; label: string; color: string; pct: number; tokens: number }> {
  const source = [...project.clients]
    .filter((c) => c.total_tokens > 0)
    .sort((a, b) => b.total_tokens - a.total_tokens);
  const total = source.reduce((sum, c) => sum + c.total_tokens, 0);
  if (total <= 0 || !source.length) {
    const fallbackId = project.clients[0]?.id ?? project.key;
    const fallbackLabel = project.clients[0]?.label ?? getVendorLabel(fallbackId, 'AI 工具');
    return [{ id: fallbackId, label: fallbackLabel, color: displayColor(getVendorColor(fallbackId)), pct: 100, tokens: project.total_tokens }];
  }
  return source.map((c) => ({
    id: c.id,
    label: getVendorLabel(c.id, c.label),
    color: displayColor(getVendorColor(c.id)),
    pct: (c.total_tokens / total) * 100,
    tokens: c.total_tokens,
  }));
}

function renderProjectDetail(project: ProjectUsageItem): string {
  const total = Math.max(1, project.total_tokens);
  const tip = (name: string, tok: number, cost: number) =>
    escapeXml(`${name} · ${formatExactTokens(tok)} 字数单位 · ${formatCost(cost)}`);
  const clientRows = [...project.clients]
    .sort((a, b) => b.total_tokens - a.total_tokens)
    .map((c) => (
      `<div class="dash-proj-detail-row" title="${tip(c.label, c.total_tokens, c.cost_usd)}">`
      + `<span class="dash-bd-name">${renderBrandIconHtml(c.id, { label: c.label, size: 18 })}<span>${escapeXml(getVendorLabel(c.id, c.label))}</span></span>`
      + `<span class="dash-proj-detail-share">${((c.total_tokens / total) * 100).toFixed(1)}%</span>`
      + `<span class="dash-proj-detail-val">${escapeXml(formatCompactTokens(c.total_tokens))}</span>`
      + `<span class="dash-proj-detail-cost">${escapeXml(formatCost(c.cost_usd))}</span>`
      + `</div>`
    ))
    .join('');

  const models = [...mergeModelUsageItems(project.models)].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 10);
  const maxModel = models.length ? models[0].total_tokens : 1;
  const isLight = document.documentElement.dataset.theme === 'light';
  const modelRows = models
    .map((m) => {
      const ratio = maxModel > 0 ? (m.total_tokens / maxModel).toFixed(4) : '0';
      const barBg = getUsageIntensityGradient(m.total_tokens / total, isLight, m.total_tokens, 'all');
      return (
        `<div class="dash-bd-row" title="${tip(`${m.model} (${m.provider})`, m.total_tokens, m.cost_usd)}">`
        + `<span class="dash-bd-name">${renderBrandIconHtml(m.model, { provider: m.provider, label: m.model, size: 18 })}<span>${escapeXml(middleEllipsisModel(m.model, 26))}</span></span>`
        + `<div class="dash-bd-bar-bg"><div class="dash-bd-bar-fill" data-bar-w="${ratio}" data-color="${escapeXml(barBg)}"></div></div>`
        + `<span class="dash-bd-val">${escapeXml(formatCompactTokens(m.total_tokens))}</span>`
        + `<span class="dash-bd-pct">${escapeXml(formatCost(m.cost_usd))}</span>`
        + `</div>`
      );
    })
    .join('');

  return (
    `<div class="dash-proj-detail">`
    + `<div class="dash-proj-detail-col">`
    + `<div class="dash-breakdown-title">AI 软件明细</div>`
    + (clientRows || '<div class="dash-sub-meta">暂无软件归属</div>')
    + `</div>`
    + `<div class="dash-proj-detail-col">`
    + `<div class="dash-breakdown-title">Top 10 模型</div>`
    + (modelRows || '<div class="dash-sub-meta">暂无模型明细</div>')
    + `</div>`
    + `</div>`
  );
}

export function renderProjects(): void {
  const listEl = byId('projectsList');
  const summaryEl = byId('projectsSummaryBar');
  if (!listEl) return;

  const periodStats = state.sn.periods[state.pp];
  const allProjects = periodStats.projects ?? [];

  const filtered = filterListItems(allProjects, state.pq, (p) => {
    const fmt = formatWorkspaceProjectName(p.key, p.label, p.path);
    const clientText = p.clients.map((c) => `${c.id} ${c.label}`).join(' ');
    const modelText = p.models.map((m) => `${m.model} ${m.provider}`).join(' ');
    return `${fmt.label} ${fmt.fullPath} ${p.label} ${p.path ?? ''} ${clientText} ${modelText}`;
  });

  const sorted = [...filtered].sort((a, b) => {
    if (state.ps === 'cost') return b.cost_usd - a.cost_usd;
    if (state.ps === 'sessions') return b.session_count - a.session_count;
    return b.total_tokens - a.total_tokens;
  });

  const totalTokens = allProjects.reduce((sum, p) => sum + p.total_tokens, 0);
  const totalCost = allProjects.reduce((sum, p) => sum + p.cost_usd, 0);
  const totalSessions = allProjects.reduce((sum, p) => sum + p.session_count, 0);
  const distinctClients = new Set<string>();
  for (const p of allProjects) {
    for (const c of p.clients) distinctClients.add(c.id);
  }
  const rankedProjects = [...allProjects].sort((a, b) => b.total_tokens - a.total_tokens);
  const topProject =
    rankedProjects.find((p) => !formatWorkspaceProjectName(p.key, p.label, p.path).isUnassigned) ??
    rankedProjects[0] ??
    null;
  const topProjectName = topProject
    ? formatWorkspaceProjectName(topProject.key, topProject.label, topProject.path).label
    : '—';

  if (summaryEl) {
    const tiles = [
      {
        label: '项目总数',
        value: `${allProjects.length} 个`,
        sub: `${getUsagePeriodLabel(state.pp)}有用量记录`,
      },
      {
        label: '项目总用量',
        value: formatCompactTokens(totalTokens),
        sub: `${formatCost(totalCost)} 累计`,
      },
      {
        label: '总对话数',
        value: formatExactTokens(totalSessions),
        sub: `覆盖 ${distinctClients.size} 个 AI 工具`,
      },
      {
        label: '最重项目',
        value: topProjectName,
        sub: topProject ? `${formatCompactTokens(topProject.total_tokens)} · ${((topProject.total_tokens / Math.max(1, totalTokens)) * 100).toFixed(1)}%` : '暂无项目记录',
      },
    ];
    summaryEl.innerHTML = tiles
      .map(
        (t) =>
          `<div class="dash-cmp-tile">`
          + `<span class="dash-cmp-k">${escapeXml(t.label)}</span>`
          + `<span class="dash-cmp-v">${escapeXml(t.value)}</span>`
          + `<span class="dash-cmp-sub">${escapeXml(t.sub)}</span>`
          + `</div>`,
      )
      .join('');
  }

  if (!allProjects.length) {
    listEl.innerHTML =
      `<div class="dash-project-empty">`
      + `<div class="dash-project-empty-title">${escapeXml(getUsagePeriodLabel(state.pp))}暂无项目用量记录</div>`
      + `<p class="dash-project-empty-desc">扫描本机 AI 客户端后，将按文件夹聚合每个项目的用量、费用与所使用软件 / 模型明细。</p>`
      + `<div class="dash-empty-actions"><button class="dash-btn-primary" type="button" data-projects-scan>立即扫描</button></div>`
      + `</div>`;
    return;
  }

  if (!sorted.length) {
    listEl.innerHTML =
      `<div class="dash-project-empty">`
      + `<div class="dash-project-empty-title">未找到匹配的项目</div>`
      + `<p class="dash-project-empty-desc">尝试调整搜索关键词或切换统计周期。</p>`
      + `</div>`;
    return;
  }

  const maxSortVal = Math.max(
    1,
    ...sorted.map((p) => (state.ps === 'cost' ? p.cost_usd : state.ps === 'sessions' ? p.session_count : p.total_tokens)),
  );
  const totalSortVal = Math.max(
    1,
    state.ps === 'cost' ? totalCost : state.ps === 'sessions' ? totalSessions : totalTokens,
  );
  const shareUnitLabel = state.ps === 'cost' ? '占总费用' : state.ps === 'sessions' ? '占总对话' : '占总用量';

  listEl.innerHTML = sorted
    .map((p) => {
      const projFmt = formatWorkspaceProjectName(p.key, p.label, p.path);
      const pathText = projFmt.isUnassigned ? '跨文件夹或未归属项目的临时对话' : projFmt.fullPath;
      const expanded = state.ex.has(p.key);
      const segList = projectGradientSegments(p);
      const sortVal = state.ps === 'cost' ? p.cost_usd : state.ps === 'sessions' ? p.session_count : p.total_tokens;
      const barFillPct = Math.max(2.5, Math.min(100, (sortVal / maxSortVal) * 100));
      const sharePct = (sortVal / totalSortVal) * 100;
      const shareText = sharePct >= 0.1 ? `${sharePct.toFixed(1)}%` : '<0.1%';
      const segments = segList
        .map(
          (seg) =>
            `<span class="dash-proj-bar-seg" style="width:${seg.pct.toFixed(4)}%;background:${escapeXml(seg.color)}" title="${escapeXml(`${seg.label}：${formatCompactTokens(seg.tokens)} (${seg.pct.toFixed(1)}%)`)}"></span>`,
        )
        .join('');
      const toolChips = segList
        .slice(0, 3)
        .map((seg) => {
          const pctStr = segList.length === 1 ? '' : ` ${Math.round(seg.pct)}%`;
          return (
            `<span class="dash-proj-tool-chip" title="${escapeXml(`${seg.label} · ${formatCompactTokens(seg.tokens)} (${seg.pct.toFixed(1)}%)`)}">`
            + `<span class="dash-proj-tool-dot" style="background:${escapeXml(seg.color)}"></span>`
            + `${renderBrandIconHtml(seg.id, { label: seg.label, size: 14 })}`
            + `<span>${escapeXml(seg.label)}${pctStr}</span>`
            + `</span>`
          );
        })
        .join('')
        + (segList.length > 3 ? `<span class="dash-proj-tool-more">+${segList.length - 3}</span>` : '');
      const cachePct = projectCacheHitRate(p).toFixed(1);
      return (
        `<article class="dash-proj-card${expanded ? ' is-open' : ''}" data-project-key="${escapeXml(p.key)}">`
        + `<button class="dash-proj-head" type="button" data-project-toggle aria-expanded="${expanded}">`
        + `<div class="dash-proj-top">`
        + `<span class="dash-proj-name">${escapeXml(projFmt.label)}</span>`
        + `<span class="dash-proj-badges"><span>${escapeXml(formatExactTokens(p.session_count))} 对话</span><span>${escapeXml(formatExactTokens(p.message_count))} 调用</span></span>`
        + `</div>`
        + `<div class="dash-proj-subrow">`
        + `<div class="dash-proj-tools">${toolChips}</div>`
        + `<div class="dash-proj-path" title="${escapeXml(pathText)}">${escapeXml(pathText)}</div>`
        + `</div>`
        + `<div class="dash-proj-bar-row">`
        + `<div class="dash-proj-bar" title="${escapeXml(`${shareUnitLabel} ${shareText}（条长按最重项目比例显示，颜色代表所用 AI 工具）`)}"><div class="dash-proj-bar-fill" style="width:${barFillPct.toFixed(2)}%">${segments}</div></div>`
        + `<span class="dash-proj-share">${shareUnitLabel} <strong>${shareText}</strong></span>`
        + `</div>`
        + `<div class="dash-proj-metrics">`
        + `<span class="dash-proj-metric"><span class="dash-proj-metric-k">总用量</span><strong title="${escapeXml(formatExactTokens(p.total_tokens))}">${escapeXml(formatCompactTokens(p.total_tokens))}</strong></span>`
        + `<span class="dash-proj-metric"><span class="dash-proj-metric-k">总费用</span><strong>${escapeXml(formatCost(p.cost_usd))}</strong></span>`
        + `<span class="dash-proj-metric"><span class="dash-proj-metric-k">缓存命中</span><strong>${cachePct}%</strong></span>`
        + `<span class="dash-proj-caret">${expanded ? '收起明细 ▴' : '查看明细 ▾'}</span>`
        + `</div>`
        + `</button>`
        + (expanded ? renderProjectDetail(p) : '')
        + `</article>`
      );
    })
    .join('');
  applyBarScales(listEl);
}

export function bindClientsProjectsEvents(): void {
  let clientsSearchTimer = 0;
  evOn(byId('clientsSearchInput'), 'input', (ev) => {
    if (ev.target instanceof HTMLInputElement) {
      const value = ev.target.value;
      window.clearTimeout(clientsSearchTimer);
      clientsSearchTimer = window.setTimeout(() => {
        state.cq = value;
        renderClients();
      }, 120);
    }
  });

  bindSeg('clientsPeriod', (btn) => {
    const p = btn.dataset.period;
    if (!isUsagePeriod(p) || state.cp === p) return undefined;
    state.cp = p;
    renderClients();
    return p;
  }, 'period');

  bindSeg('clientsSort', (btn) => {
    const s = btn.dataset.sort;
    if (!isClientSort(s) || state.cs === s) return undefined;
    state.cs = s;
    renderClients();
    return s;
  }, 'sort');

  let projectsSearchTimer = 0;
  evOn(byId('projectsSearchInput'), 'input', (ev) => {
    if (ev.target instanceof HTMLInputElement) {
      const value = ev.target.value;
      window.clearTimeout(projectsSearchTimer);
      projectsSearchTimer = window.setTimeout(() => {
        state.pq = value;
        renderProjects();
      }, 120);
    }
  });

  bindSeg('projectsPeriod', (btn) => {
    const p = btn.dataset.period;
    if (!isUsagePeriod(p) || state.pp === p) return undefined;
    state.pp = p;
    renderProjects();
    return p;
  }, 'period');

  bindSeg('projectsSort', (btn) => {
    const s = btn.dataset.sort;
    if (!isProjectSort(s) || state.ps === s) return undefined;
    state.ps = s;
    renderProjects();
    return s;
  }, 'sort');

  evOn(byId('projectsList'), 'click', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    if (target.closest('[data-projects-scan]')) {
      void hooks.triggerRefresh(true);
      return;
    }
    const toggle = target.closest('[data-project-toggle]');
    const card = target.closest('[data-project-key]');
    if (!toggle || !card) return;
    const key = card.getAttribute('data-project-key');
    if (!key) return;
    const nowOpen = !state.ex.has(key);
    if (nowOpen) state.ex.add(key);
    else state.ex.delete(key);
    if (card instanceof HTMLElement) {
      card.classList.toggle('is-open', nowOpen);
      setAttr(toggle, 'aria-expanded', String(nowOpen));
      const caret = card.querySelector('.dash-proj-caret');
      if (caret) caret.textContent = nowOpen ? '收起明细 ▴' : '查看明细 ▾';
      const existing = card.querySelector('.dash-proj-detail');
      if (nowOpen) {
        if (!existing) {
          const project = (state.sn.periods[state.pp].projects ?? []).find((p) => p.key === key);
          if (project) {
            const wrapper = domEl('div');
            wrapper.innerHTML = renderProjectDetail(project);
            const detail = wrapper.firstElementChild;
            if (detail instanceof HTMLElement) {
              card.appendChild(detail);
              applyBarScales(detail);
            }
          }
        }
      } else if (existing) {
        existing.remove();
      }
    }
  });
}

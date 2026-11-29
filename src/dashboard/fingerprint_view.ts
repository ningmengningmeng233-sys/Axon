import { renderBrandIconHtml } from '../shared/brand_icons.ts';
import { formatCompactTokens, formatReadableMoneyFromUsd, getVendorLabel } from '../shared/format.ts';
import { formatIpcError, ipc, isTauriRuntime } from '../shared/ipc.ts';
import type { DiscoveredEndpoint, FingerprintBaseline, FingerprintReport, MonitorSnapshot } from '../shared/ipc.ts';
import { escapeXml as x } from './charts.ts';

export interface FingerprintController {
  render: (snapshot: MonitorSnapshot) => void;
  prefillModel: (model: string, providerHint?: string) => void;
  ensureLoaded: () => Promise<void>;
}

const VM: Record<string, [string, string]> = {
  verified: ['验血一致', 'ok'],
  collected: ['采集完成', 'info'],
  drift: ['轻度漂移', 'warn'],
  warning: ['能力异常', 'warn'],
  mismatch: ['疑似套壳', 'err'],
};

const CAP: Record<string, [string, string]> = {
  pass: ['原生通过', 'ok'],
  verified_signed: ['签名验真', 'ok'],
  present_unsigned: ['有思维链(无签名)', 'info'],
  degraded_text: ['退化纯文本', 'warn'],
  stripped: ['疑似被剥离', 'err'],
  not_applicable: ['标准模式', 'muted'],
  error: ['探针报错', 'err'],
};

const inferProto = (m: string, p?: string): 'openai' | 'anthropic' | 'gemini' => {
  const s = `${m} ${p ?? ''}`.toLowerCase();
  return s.includes('claude') || s.includes('anthropic') ? 'anthropic' : s.includes('gemini') || s.includes('google') ? 'gemini' : 'openai';
};

const defUrl = (p: string) =>
  p === 'anthropic' ? 'https://api.anthropic.com' : p === 'gemini' ? 'https://generativelanguage.googleapis.com' : 'https://api.openai.com/v1';

export function createFingerprintController(showToast: (msg: string) => void): FingerprintController {
  let loaded = false;
  let probing = false;
  let endpoints: DiscoveredEndpoint[] = [];
  let baselines: FingerprintBaseline[] = [];
  let epId = '';
  let baseId = '';
  let mode: 'quick' | 'deep' = 'quick';
  let report: FingerprintReport | null = null;
  let snap: MonitorSnapshot | null = null;
  let bound = false;

  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;

  const pickEp = (id: string) => {
    epId = id;
    const ep = endpoints.find((e) => e.id === id);
    const pr = $<HTMLSelectElement>('fpProtocol');
    const url = $<HTMLInputElement>('fpBaseUrl');
    const key = $<HTMLInputElement>('fpApiKey');
    const mod = $<HTMLInputElement>('fpModel');
    const hint = $('fpKeyHint');
    if (ep) {
      if (pr) pr.value = ep.protocol;
      if (url) url.value = ep.base_url;
      if (mod && !mod.value.trim()) mod.value = ep.model_hint;
      if (key) {
        key.value = '';
        key.placeholder = ep.has_key ? `已就绪本机凭据(${ep.key_masked})，留空即用` : '本地引擎免 Key，或填自定义 Key';
      }
      if (hint) hint.textContent = `${ep.source_label} · 仅内存发探针，不落盘`;
    } else {
      if (key) key.placeholder = '输入 API Key（仅本次内存验血，不存明文）';
      if (hint) hint.textContent = '支持 OpenAI 兼容 / Claude / Gemini 中转站或直连';
    }
  };

  const renderSel = () => {
    const es = $<HTMLSelectElement>('fpEndpointSelect');
    if (es) {
      es.innerHTML = `<option value="">手动输入中转站 / 官方地址</option>${endpoints
        .map((e) => `<option value="${x(e.id)}"${e.id === epId ? ' selected' : ''}>${x(e.label)} · ${x(e.key_masked || '无 Key')}</option>`)
        .join('')}`;
      es.value = epId;
    }
    const bs = $<HTMLSelectElement>('fpBaselineSelect');
    if (bs) {
      bs.innerHTML = `<option value="">自动匹配同模型基线</option>${baselines
        .map((b) => `<option value="${x(b.id)}"${b.id === baseId ? ' selected' : ''}>${x(b.name)} [${x(b.digest)}]</option>`)
        .join('')}`;
      bs.value = baseId;
    }
  };

  const renderBases = () => {
    const host = $('fpBaselinesList');
    if (!host) return;
    if (!baselines.length) {
      host.innerHTML = `<div class="fp-em">暂未保存基线。<br/>建议先用可信官方渠道验一次并「存为本机基线」，以后测中转站可算出精确 D_JS 相似度。</div>`;
      return;
    }
    host.innerHTML = baselines
      .map((b) => {
        const dt = new Date(b.created_at_ms || Date.now()).toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' });
        const tk = b.tokenizer_delta != null ? `分词 Δ${b.tokenizer_delta}` : '分词 —';
        return `<div class="fp-bi${b.id === baseId ? ' is-selected' : ''}"><div class="fp-bt"><span class="fp-bn">${renderBrandIconHtml(b.claimed_model, { size: 16 })}<strong>${x(b.name)}</strong></span><code class="fp-dg">${x(b.digest)}</code></div><div class="fp-bm">${x(b.returned_model || b.claimed_model)} · ${x(tk)} · ${x(b.host_hint)} · ${dt}</div><div class="fp-ba"><button class="dash-mini-btn" data-fp-u="${x(b.id)}">以此对比</button><button class="dash-mini-btn fp-db" data-fp-d="${x(b.id)}">删除</button></div></div>`;
      })
      .join('');
  };

  const renderArchive = (s: MonitorSnapshot) => {
    const host = $('fpArchiveGrid');
    if (!host) return;
    const list = [...(s.periods.all?.models ?? [])].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 12);
    if (!list.length) {
      host.innerHTML = `<div class="fp-em">暂无本机已扫模型，可在下方直接填任意 API 验血。</div>`;
      return;
    }
    host.innerHTML = list
      .map((m) => {
        const p = m.input_tokens + m.cache_read_tokens;
        const hit = p > 0 ? Math.round((m.cache_read_tokens / p) * 100) : 0;
        const spd = m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)}ms/1k` : '—';
        const cost = formatReadableMoneyFromUsd(m.cost_usd, s.currency, s.usd_to_cny);
        const low = m.model.toLowerCase();
        const pinned = baselines.some((b) => b.claimed_model.toLowerCase().includes(low) || low.includes(b.claimed_model.toLowerCase()));
        return `<div class="fp-ac"><div class="fp-ah"><span class="fp-an" title="${x(`${m.model} (${m.provider})`)}">${renderBrandIconHtml(m.model, { provider: m.provider, size: 18 })}<span>${x(m.model)}</span></span><button class="dash-mini-btn" data-fp-m="${x(m.model)}" data-fp-p="${x(m.provider)}">验指纹</button></div><div class="fp-am">${x(getVendorLabel(m.client_id))} · ${x(formatCompactTokens(m.total_tokens))} · ${x(cost)}</div><div class="fp-as"><span>速度 ${x(spd)}</span><span>缓存 ${hit}%</span><span class="fp-tg ${pinned ? 'ok' : 'muted'}">${pinned ? '已存基线' : '未存基线'}</span></div></div>`;
      })
      .join('');
  };

  const renderReport = () => {
    const host = $('fpReportHost');
    if (!host) return;
    if (probing) {
      host.innerHTML = `<div class="fp-ld">并行执行四维验血中（协议响应头 → 分词器校准 → 工具/思维链签名 → 单 Token 行为分布）…</div>`;
      return;
    }
    const r = report;
    if (!r) {
      host.innerHTML = `<div class="fp-em">点上方本机模型「验指纹」，或填写 Base URL / Key / 模型名后点「开始验血」。<br/>快速模式约 1～2 秒（不足 $0.001）；深度模式采样 18 条单 Token 分布，计算 D_JS 散度。</div>`;
      return;
    }
    const [vl, vc] = VM[r.verdict] ?? VM.collected;
    const [tl, tc] = CAP[r.capabilities.tool_use.status] ?? [r.capabilities.tool_use.status, 'muted'];
    const [hl, hc] = CAP[r.capabilities.thinking.status] ?? [r.capabilities.thinking.status, 'muted'];
    const tok = r.tokenizer.pure_delta_tokens != null ? `Δ ${r.tokenizer.pure_delta_tokens} tok` : '未提供';

    const cells = r.behavioral
      .map((c) => {
        const es = Object.entries(c.counts).sort((a, b) => b[1] - a[1]).slice(0, 5);
        const tot = Math.max(1, c.samples);
        const bars = es.length
          ? es
              .map(([t, n]) => {
                const pct = Math.round((n / tot) * 100);
                return `<div class="fp-dr"><span class="fp-dt">${x(t)}</span><div class="fp-dk"><div class="fp-df" style="width:${pct}%"></div></div><span class="fp-dp">${pct}%(${n})</span></div>`;
              })
              .join('')
          : `<div class="fp-es">无有效采样</div>`;
        const js = c.jsd_vs_baseline != null ? `D_JS ${c.jsd_vs_baseline.toFixed(3)}` : `熵 ${c.entropy_bits.toFixed(2)}b`;
        return `<div class="fp-cc"><div class="fp-ch"><span>${x(c.title)}</span><small>${x(js)}</small></div><div class="fp-dl">${bars}</div></div>`;
      })
      .join('');

    const hdrs = r.metadata.headers_observed.length
      ? `<div class="fp-hs">${r.metadata.headers_observed
          .slice(0, 6)
          .map((h) => `<span class="fp-hc" title="${x(h.value)}">${x(h.name)}: ${x(h.value.slice(0, 24))}</span>`)
          .join('')}</div>`
      : '';

    host.innerHTML = `<div class="fp-vb is-${vc}"><div class="fp-vm"><span class="fp-vp is-${vc}">${x(vl)} · ${r.confidence_score}分</span><strong class="fp-vt">${x(r.headline)}</strong></div><div class="fp-va"><code class="fp-dg">${x(r.digest)}</code><button class="dash-mini-btn" id="fpSaveBaseBtn">存为本机基线</button><button class="dash-mini-btn" id="fpCopyReportBtn">复制报告</button></div></div><div class="fp-mg"><div class="fp-mt"><small>返回模型 / 通道</small><strong>${x(r.metadata.returned_model || '未回显')}</strong><span>${x(r.metadata.channel_hint)} · ${r.metadata.ttft_ms}ms</span></div><div class="fp-mt"><small>分词器指纹</small><strong>${x(tok)}</strong><span>校准 ${r.tokenizer.calibration_prompt_tokens ?? '—'} − 基线 ${r.tokenizer.hi_prompt_tokens ?? '—'}</span></div><div class="fp-mt"><small>原生工具 / 思维签名</small><strong><span class="fp-tg ${tc}">工具:${x(tl)}</span> <span class="fp-tg ${hc}">思考:${x(hl)}</span></strong><span>${r.metadata.system_fingerprint ? `sys_fp:${x(r.metadata.system_fingerprint)}` : `${r.total_requests}次(${r.failed_requests}失败)`}</span></div><div class="fp-mt"><small>基线散度 (JSD)</small><strong>${r.comparison ? `相似度 ${r.comparison.similarity_pct}%` : '未对比基线'}</strong><span>${r.comparison ? `D_JS=${r.comparison.mean_jsd.toFixed(3)} · ${x(r.comparison.baseline_name)}` : '可点右上角存为基线'}</span></div></div><div class="fp-cg">${cells}</div>${hdrs}<ul class="fp-fn">${r.findings.map((f) => `<li>${x(f)}</li>`).join('')}</ul>`;

    $('fpSaveBaseBtn')?.addEventListener('click', () => {
      if (!report || !isTauriRuntime()) return;
      void ipc
        .saveFingerprintBaseline(`${report.metadata.requested_model} (${report.host_hint})`, report)
        .then((saved) => {
          baselines = [saved, ...baselines.filter((b) => b.id !== saved.id)];
          baseId = saved.id;
          renderSel();
          renderBases();
          if (snap) renderArchive(snap);
          showToast(`已存基线：${saved.name}`);
        })
        .catch((e) => showToast(`保存失败：${formatIpcError(e)}`));
    });
    $('fpCopyReportBtn')?.addEventListener('click', () => {
      const txt = [
        `【智枢模型指纹报告】${r.digest}`,
        `结论：${r.headline}（${r.confidence_score}/100）`,
        `请求：${r.metadata.requested_model} | 返回：${r.metadata.returned_model ?? '未回显'}`,
        `通道：${r.metadata.channel_hint} | 首包：${r.metadata.ttft_ms}ms`,
        `分词器：${r.tokenizer.family_hint}`,
        `能力：Tool=${r.capabilities.tool_use.status} | Thinking=${r.capabilities.thinking.status}`,
        ...r.findings.map((f) => `- ${f}`),
      ].join('\n');
      void navigator.clipboard?.writeText(txt).then(() => showToast('报告已复制（不含密钥）'));
    });
  };

  const runProbe = async () => {
    if (probing) return;
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    const mod = $<HTMLInputElement>('fpModel');
    const model = mod?.value.trim() ?? '';
    if (!model) {
      showToast('请先填写模型名称');
      mod?.focus();
      return;
    }
    const protocol = ($<HTMLSelectElement>('fpProtocol')?.value as 'openai' | 'anthropic' | 'gemini') || 'openai';
    const base_url = $<HTMLInputElement>('fpBaseUrl')?.value.trim() || defUrl(protocol);
    const api_key = $<HTMLInputElement>('fpApiKey')?.value.trim() || null;

    probing = true;
    const btn = $<HTMLButtonElement>('fpRunBtn');
    if (btn) {
      btn.disabled = true;
      btn.textContent = mode === 'deep' ? '深度验血中…' : '快速验血中…';
    }
    renderReport();
    try {
      report = await ipc.runModelFingerprint({
        protocol,
        base_url,
        api_key,
        endpoint_id: epId || null,
        model,
        mode,
        baseline_id: baseId || null,
      });
      showToast(`验血完成：${report.digest}`);
    } catch (e) {
      showToast(`验血失败：${formatIpcError(e)}`);
    } finally {
      probing = false;
      if (btn) {
        btn.disabled = false;
        btn.textContent = '开始验血';
      }
      renderReport();
    }
  };

  const bindOnce = () => {
    if (bound) return;
    bound = true;
    $<HTMLSelectElement>('fpEndpointSelect')?.addEventListener('change', (e) => pickEp((e.target as HTMLSelectElement).value));
    $<HTMLSelectElement>('fpProtocol')?.addEventListener('change', (e) => {
      const u = $<HTMLInputElement>('fpBaseUrl');
      if (u && !epId) u.value = defUrl((e.target as HTMLSelectElement).value);
    });
    $<HTMLSelectElement>('fpBaselineSelect')?.addEventListener('change', (e) => {
      baseId = (e.target as HTMLSelectElement).value;
      renderBases();
    });
    document.querySelector('[data-control="fpMode"]')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('.seg-btn') : null;
      if (!b) return;
      mode = b.dataset.mode === 'deep' ? 'deep' : 'quick';
      document.querySelectorAll('[data-control="fpMode"] .seg-btn').forEach((n) => n.classList.toggle('active', (n as HTMLElement).dataset.mode === mode));
    });
    $('fpRunBtn')?.addEventListener('click', () => void runProbe());
    $('fpRediscoverBtn')?.addEventListener('click', () => {
      loaded = false;
      void ensureLoaded().then(() => showToast(`已扫描本机渠道（${endpoints.length}项）`));
    });
    $('fpArchiveGrid')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-m]') : null;
      if (!b) return;
      prefillModel(b.dataset.fpM ?? '', b.dataset.fpP ?? '');
      $('fpWorkbench')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    });
    $('fpBaselinesList')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null;
      const u = el?.closest<HTMLElement>('[data-fp-u]');
      if (u) {
        baseId = u.dataset.fpU ?? '';
        const b = baselines.find((k) => k.id === baseId);
        const mod = $<HTMLInputElement>('fpModel');
        if (b && mod && !mod.value.trim()) mod.value = b.claimed_model;
        renderSel();
        renderBases();
        return;
      }
      const d = el?.closest<HTMLElement>('[data-fp-d]');
      if (d && isTauriRuntime()) {
        const id = d.dataset.fpD ?? '';
        void ipc
          .deleteFingerprintBaseline(id)
          .then((next) => {
            baselines = next;
            if (baseId === id) baseId = '';
            renderSel();
            renderBases();
            if (snap) renderArchive(snap);
            showToast('已删除基线');
          })
          .catch((err) => showToast(`删除失败：${formatIpcError(err)}`));
      }
    });
  };

  const ensureLoaded = async () => {
    bindOnce();
    if (!loaded && isTauriRuntime()) {
      loaded = true;
      try {
        [endpoints, baselines] = await Promise.all([ipc.discoverFingerprintEndpoints(), ipc.listFingerprintBaselines()]);
      } catch {
        endpoints = [];
        baselines = [];
      }
    }
    renderSel();
    renderBases();
    renderReport();
  };

  const prefillModel = (model: string, providerHint?: string) => {
    bindOnce();
    const clean = model.trim();
    if (!clean) return;
    const p = inferProto(clean, providerHint);
    const hit = endpoints.find((e) => e.protocol === p && e.has_key);
    if (hit) {
      pickEp(hit.id);
      renderSel();
    } else {
      epId = '';
      renderSel();
      const pr = $<HTMLSelectElement>('fpProtocol');
      const u = $<HTMLInputElement>('fpBaseUrl');
      if (pr) pr.value = p;
      if (u) u.value = defUrl(p);
      pickEp('');
    }
    const mod = $<HTMLInputElement>('fpModel');
    if (mod) mod.value = clean;
    showToast(`已预填「${clean}」，可点开始验血`);
  };

  return {
    render: (s) => {
      snap = s;
      bindOnce();
      renderArchive(s);
      if (!loaded) void ensureLoaded();
      else {
        renderBases();
        renderReport();
      }
    },
    prefillModel,
    ensureLoaded,
  };
}

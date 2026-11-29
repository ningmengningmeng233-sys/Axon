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
  verified: ['正品一致', 'ok'], collected: ['体检正常', 'ok'], drift: ['轻度漂移', 'warn'], warning: ['能力异常', 'warn'], mismatch: ['疑似套壳', 'err'],
};
const CAP: Record<string, [string, string]> = {
  pass: ['正常', 'ok'], verified_signed: ['满血签名', 'ok'], present_unsigned: ['无签名', 'info'], degraded_text: ['退化', 'warn'], stripped: ['被阉割', 'err'], not_applicable: ['标准', 'muted'], error: ['异常', 'err'],
};
const EP_CID: Record<string, string> = { 'local-claude-code': 'claude', 'local-codex': 'codex', 'local-zcode': 'zcode', 'local-ollama': 'ollama', 'local-lmstudio': 'lmstudio' };
const protoOf = (m: string, p?: string): 'openai' | 'anthropic' | 'gemini' => /claude|anthropic/i.test(`${m} ${p ?? ''}`) ? 'anthropic' : /gemini|google/i.test(`${m} ${p ?? ''}`) ? 'gemini' : 'openai';
const urlOf = (p: string) => p === 'anthropic' ? 'https://api.anthropic.com' : p === 'gemini' ? 'https://generativelanguage.googleapis.com' : 'https://api.openai.com/v1';
const B = (attr: string, txt: string, cls = '') => `<button class="dash-mini-btn${cls}" ${attr}>${txt}</button>`;
const T = (cls: string, txt: string) => `<span class="fp-tg ${cls}">${x(txt)}</span>`;
const M = (k: string, v: string, s: string) => `<div class="fp-mt"><small>${k}</small><strong>${v}</strong><span>${s}</span></div>`;

export function createFingerprintController(showToast: (msg: string) => void): FingerprintController {
  let loaded = false, probing = false, manual = false, bound = false;
  let title = '', baseId = '', mode: 'quick' | 'deep' = 'quick', activeIdx = 0;
  let eps: DiscoveredEndpoint[] = [], bases: FingerprintBaseline[] = [], batch: { label: string; report?: FingerprintReport; error?: string }[] = [];
  let report: FingerprintReport | null = null, snap: MonitorSnapshot | null = null;
  let lastReq: { epId: string; protocol: 'openai' | 'anthropic' | 'gemini'; base_url: string; api_key: string | null; model: string } | null = null;
  const resMap = new Map<string, FingerprintReport>();
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;

  const readyEps = () => eps.filter((e) => e.has_key || snap?.local_runtimes?.some((r) => r.running && e.id === `local-${r.id}`));
  const epFor = (cid: string) => readyEps().find((e) => EP_CID[e.id] === cid.toLowerCase());
  const bestModel = (e: DiscoveredEndpoint) => {
    const c = EP_CID[e.id];
    return (c && [...(snap?.periods.all?.models ?? [])].filter((i) => i.client_id.toLowerCase() === c).sort((a, b) => b.total_tokens - a.total_tokens)[0]?.model) || e.model_hint;
  };
  const toggleManual = (o?: boolean) => {
    manual = o ?? !manual;
    $('fpWorkbench')?.classList.toggle('hidden', !manual);
    const b = $('fpManualToggle'); if (b) b.textContent = manual ? '收起手动 ▴' : '手动测中转站 ▾';
  };

  const paintAll = () => {
    const ready = readyEps(), sum = $('fpAutoSummary'), ab = $<HTMLButtonElement>('fpAutoAllBtn'), bar = $('fpChannelsBar');
    if (sum) sum.textContent = ready.length ? `已识别 ${ready.length} 个本机渠道（${ready.map((e) => e.label.split(' ')[0]).join('·')}），点右侧一键全自动体检` : '本机多为客户端账号托管；如需测中转站，点「手动测中转站」';
    if (ab) { ab.disabled = probing; ab.textContent = probing ? '体检中…' : ready.length ? `⚡ 一键体检(${ready.length})` : '⚡ 测中转站'; }
    if (bar) {
      bar.classList.toggle('hidden', !ready.length);
      bar.innerHTML = ready.map((e) => {
        const bm = bestModel(e);
        return `<div class="fp-cp">${renderBrandIconHtml(EP_CID[e.id] ?? e.protocol, { size: 16 })}<div class="fp-ct"><strong>${x(e.label)}</strong><span>${x(bm)} · ${x(e.key_masked)}</span></div>${B(`data-fp-ep="${x(e.id)}" data-fp-epm="${x(bm)}"${probing ? ' disabled' : ''}`, '验货')}</div>`;
      }).join('');
    }
    const bl = $('fpBaselinesList');
    if (bl) {
      bl.innerHTML = bases.length
        ? bases.map((b) => `<div class="fp-bi${b.id === baseId ? ' is-selected' : ''}"><div class="fp-bt"><span class="fp-bn">${renderBrandIconHtml(b.claimed_model, { size: 16 })}<strong>${x(b.name)}</strong></span><span class="fp-bm">${new Date(b.created_at_ms || Date.now()).toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' })}</span></div><div class="fp-ba">${B(`data-fp-u="${x(b.id)}"`, '设为基准')}${B(`data-fp-d="${x(b.id)}"`, '删除', ' fp-db')}</div></div>`).join('')
        : `<div class="fp-em">首次体检通过自动留档，下次再测自动对比防降智。</div>`;
    }
    const ag = $('fpArchiveGrid');
    if (ag && snap) {
      const list = [...(snap.periods.all?.models ?? [])].sort((a, b) => b.total_tokens - a.total_tokens).slice(0, 12);
      ag.innerHTML = list.length
        ? list.map((m) => {
            const p = m.input_tokens + m.cache_read_tokens, hit = p > 0 ? Math.round((m.cache_read_tokens / p) * 100) : 0;
            const ep = epFor(m.client_id), r = resMap.get(m.model.toLowerCase());
            const [rl, rc] = r ? (VM[r.verdict] ?? VM.collected) : ep ? ['可自动测', 'ok'] : ['客户端托管', 'muted'];
            return `<div class="fp-ac"><div class="fp-ah"><span class="fp-an" title="${x(`${m.model} (${m.provider})`)}">${renderBrandIconHtml(m.model, { provider: m.provider, size: 18 })}<span>${x(m.model)}</span></span>${B(`data-fp-m="${x(m.model)}" data-fp-p="${x(m.provider)}" data-fp-c="${x(m.client_id)}"${probing ? ' disabled' : ''}`, ep ? '一键测' : '测中转')}</div><div class="fp-am">${x(getVendorLabel(m.client_id))} · ${x(formatCompactTokens(m.total_tokens))} · ${x(formatReadableMoneyFromUsd(m.cost_usd, snap!.currency, snap!.usd_to_cny))}</div><div class="fp-as"><span>速度 ${m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)}ms/1k` : '—'}</span><span>缓存 ${hit}%</span>${T(rc, r ? `${rl} ${r.confidence_score}分` : rl)}</div></div>`;
          }).join('')
        : `<div class="fp-em">暂无本机模型记录，点「手动测中转站」验货。</div>`;
    }
    paintReport();
  };

  const paintReport = () => {
    const host = $('fpReportHost'); if (!host) return;
    if (probing) { host.innerHTML = `<div class="fp-ld">正在自动体检「${x(title)}」… 核对回显、切词、工具/思考能力与回答特征（约 1~2 秒）</div>`; return; }
    const bHtml = batch.length > 1
      ? `<div class="fp-bs">${batch.map((it, i) => {
          const [t, c] = it.error ? ['失败', 'err'] : it.report ? [`${(VM[it.report.verdict] ?? VM.collected)[0]} ${it.report.confidence_score}分`, (VM[it.report.verdict] ?? VM.collected)[1]] : ['待测', 'muted'];
          return `<button class="fp-ba2${i === activeIdx ? ' is-on' : ''}" data-fp-bi="${i}"><span>${x(it.label)}</span>${T(c, t)}</button>`;
        }).join('')}</div>`
      : '';
    const err = batch[activeIdx]?.error;
    if (err) { host.innerHTML = `${bHtml}<div class="fp-vb is-err"><div class="fp-vm"><span class="fp-vp is-err">连接失败</span><strong class="fp-vt">${x(batch[activeIdx].label)}</strong></div><span class="fp-kh">${x(err)}</span></div>`; return; }
    const r = report;
    if (!r) { host.innerHTML = `${bHtml}<div class="fp-em">点上方 <strong>「⚡ 一键体检」</strong> 或卡片 <strong>「一键测」</strong>，发几条极短测试题（不到 1 分钱）自动查套壳/降智。</div>`; return; }
    const [vl, vc] = VM[r.verdict] ?? VM.collected, [tl, tc] = CAP[r.capabilities.tool_use.status] ?? [r.capabilities.tool_use.status, 'muted'], [hl, hc] = CAP[r.capabilities.thinking.status] ?? [r.capabilities.thinking.status, 'muted'];
    const cells = r.behavioral.map((c) => {
      const es = Object.entries(c.counts).sort((a, b) => b[1] - a[1]).slice(0, 4), tot = Math.max(1, c.samples);
      const bars = es.length ? es.map(([t, n]) => { const pct = Math.round((n / tot) * 100); return `<div class="fp-dr"><span class="fp-dt">${x(t)}</span><div class="fp-dk"><div class="fp-df" style="width:${pct}%"></div></div><span class="fp-dp">${pct}%</span></div>`; }).join('') : `<div class="fp-es">无采样</div>`;
      return `<div class="fp-cc"><div class="fp-ch"><span>${x(c.title)}</span><small>${c.jsd_vs_baseline != null ? `差异 ${c.jsd_vs_baseline.toFixed(3)}` : `熵 ${c.entropy_bits.toFixed(2)}`}</small></div><div class="fp-dl">${bars}</div></div>`;
    }).join('');
    const hdrs = r.metadata.headers_observed.length ? `<div class="fp-hs">${r.metadata.headers_observed.slice(0, 6).map((h) => `<span class="fp-hc" title="${x(h.value)}">${x(h.name)}: ${x(h.value.slice(0, 22))}</span>`).join('')}</div>` : '';
    host.innerHTML = `${bHtml}<div class="fp-vb is-${vc}"><div class="fp-vm"><span class="fp-vp is-${vc}">${x(vl)} · ${r.confidence_score}分</span><strong class="fp-vt">${x(r.headline)}</strong></div><div class="fp-va">${r.mode === 'quick' && lastReq ? B('id="fpDeepBtn"', '深度复检') : ''}${B('id="fpCopyBtn"', '复制报告')}</div></div><div class="fp-mg">${M('真实身份与线路', x(r.metadata.returned_model || '未回显'), `${x(r.metadata.channel_hint)} · 首字 ${r.metadata.ttft_ms}ms`)}${M('切词指纹', x(r.tokenizer.pure_delta_tokens != null ? `切词 Δ${r.tokenizer.pure_delta_tokens}` : '未返回切词数'), x(r.tokenizer.family_hint))}${M('满血能力', `${T(tc, `工具:${tl}`)} ${T(hc, `思考:${hl}`)}`, `共测 ${r.total_requests} 题(${r.failed_requests}失败)`)}${M('前后稳定度', r.comparison ? `一致 ${r.comparison.similarity_pct}%` : '首次已自动留档', r.comparison ? x(r.comparison.baseline_name) : '下次再测自动对比')}</div><ul class="fp-fn">${r.findings.map((f) => `<li>${x(f)}</li>`).join('')}</ul><details class="fp-det"><summary>专业技术取证（回答分布、响应头 · ${x(r.digest)}）</summary><div class="fp-cg">${cells}</div>${hdrs}</details>`;
    $('fpDeepBtn')?.addEventListener('click', () => lastReq && void runOne({ ...lastReq, mode: 'deep', title: `${lastReq.model} 深度复检` }));
    $('fpCopyBtn')?.addEventListener('click', () => void navigator.clipboard?.writeText([`【智枢体检】${r.digest}`, `${r.headline} (${r.confidence_score}/100)`, `请求:${r.metadata.requested_model} | 返回:${r.metadata.returned_model ?? '未回显'}`, `线路:${r.metadata.channel_hint} | ${r.metadata.ttft_ms}ms`, ...r.findings.map((f) => `- ${f}`)].join('\n')).then(() => showToast('报告已复制')));
  };

  const autoSave = async (r: FingerprintReport) => {
    if (!isTauriRuntime() || r.failed_requests > 0 || !r.metadata.model_echo_match || r.verdict === 'mismatch') return;
    if (bases.some((b) => b.claimed_model.toLowerCase() === r.metadata.requested_model.toLowerCase() && b.host_hint.toLowerCase() === r.host_hint.toLowerCase())) return;
    try { const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model} (${r.host_hint})`, r); bases = [s, ...bases.filter((b) => b.id !== s.id)]; } catch {}
  };

  const runOne = async (o: { epId: string; protocol: 'openai' | 'anthropic' | 'gemini'; base_url: string; api_key: string | null; model: string; mode: 'quick' | 'deep'; title: string }) => {
    if (probing) return;
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    probing = true; title = o.title; batch = []; activeIdx = 0; lastReq = o; paintAll();
    try {
      const r = await ipc.runModelFingerprint({ protocol: o.protocol, base_url: o.base_url, api_key: o.api_key, endpoint_id: o.epId || null, model: o.model, mode: o.mode, baseline_id: baseId || null });
      report = r; resMap.set(o.model.toLowerCase(), r); await autoSave(r);
      showToast(`体检完成：${(VM[r.verdict] ?? VM.collected)[0]} (${r.confidence_score}分)`);
    } catch (e) { batch = [{ label: o.title, error: formatIpcError(e) }]; report = null; showToast(`体检失败：${formatIpcError(e)}`); }
    finally { probing = false; paintAll(); }
  };

  const runAll = async () => {
    if (probing) return;
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    const ready = readyEps();
    if (!ready.length) { toggleManual(true); return showToast('暂无外部密钥，已展开手动测中转站'); }
    probing = true; batch = []; activeIdx = 0; report = null;
    for (const ep of ready) {
      const m = bestModel(ep), lbl = `${ep.label.split(' ')[0]} · ${m}`;
      title = lbl; paintAll();
      try {
        const r = await ipc.runModelFingerprint({ protocol: ep.protocol, base_url: ep.base_url, api_key: null, endpoint_id: ep.id, model: m, mode: 'quick', baseline_id: null });
        batch.push({ label: lbl, report: r }); resMap.set(m.toLowerCase(), r); await autoSave(r);
        if (!report) { report = r; activeIdx = batch.length - 1; lastReq = { epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m }; }
      } catch (e) { batch.push({ label: lbl, error: formatIpcError(e) }); }
    }
    probing = false; paintAll(); showToast(`自动体检完成（共 ${batch.length} 渠道）`);
  };

  const pickModel = (model: string, provider?: string, cid?: string) => {
    bind(); const clean = model.trim(); if (!clean) return;
    const ep = cid ? epFor(cid) : undefined;
    if (ep) return void runOne({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: clean, mode: 'quick', title: `${getVendorLabel(cid ?? '')} · ${clean}` });
    const p = protoOf(clean, provider), pr = $<HTMLSelectElement>('fpProtocol'), u = $<HTMLInputElement>('fpBaseUrl'), mod = $<HTMLInputElement>('fpModel');
    if (pr) pr.value = p; if (u) u.value = urlOf(p); if (mod) mod.value = clean;
    toggleManual(true); $('fpWorkbench')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    showToast(`「${clean}」为客户端托管登录；如需测第三方中转站，填好网址密钥点开始即可`);
  };

  const bind = () => {
    if (bound) return; bound = true;
    $('fpAutoAllBtn')?.addEventListener('click', () => void runAll());
    $('fpManualToggle')?.addEventListener('click', () => toggleManual());
    $<HTMLSelectElement>('fpProtocol')?.addEventListener('change', (e) => { const u = $<HTMLInputElement>('fpBaseUrl'); if (u && !u.value.trim()) u.value = urlOf((e.target as HTMLSelectElement).value); });
    document.querySelector('[data-control="fpMode"]')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('.seg-btn') : null; if (!b) return;
      mode = b.dataset.mode === 'deep' ? 'deep' : 'quick';
      document.querySelectorAll('[data-control="fpMode"] .seg-btn').forEach((n) => n.classList.toggle('active', (n as HTMLElement).dataset.mode === mode));
    });
    $('fpRunBtn')?.addEventListener('click', () => {
      const mod = $<HTMLInputElement>('fpModel'), m = mod?.value.trim() ?? '';
      if (!m) { showToast('请填要测的模型名'); mod?.focus(); return; }
      const p = ($<HTMLSelectElement>('fpProtocol')?.value as 'openai' | 'anthropic' | 'gemini') || 'openai';
      void runOne({ epId: '', protocol: p, base_url: $<HTMLInputElement>('fpBaseUrl')?.value.trim() || urlOf(p), api_key: $<HTMLInputElement>('fpApiKey')?.value.trim() || null, model: m, mode, title: m });
    });
    $('fpRediscoverBtn')?.addEventListener('click', () => { loaded = false; void ensureLoaded().then(() => showToast(`已重扫（就绪 ${readyEps().length} 渠道）`)); });
    $('fpChannelsBar')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-ep]') : null; if (!b) return;
      const ep = eps.find((k) => k.id === b.dataset.fpEp); if (!ep) return;
      const m = b.dataset.fpEpm || ep.model_hint;
      void runOne({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m, mode: 'quick', title: `${ep.label.split(' ')[0]} · ${m}` });
    });
    $('fpReportHost')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-bi]') : null; if (!b) return;
      const i = Number(b.dataset.fpBi); if (batch[i]) { activeIdx = i; report = batch[i].report ?? null; paintReport(); }
    });
    $('fpArchiveGrid')?.addEventListener('click', (e) => {
      const b = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-fp-m]') : null;
      if (b) pickModel(b.dataset.fpM ?? '', b.dataset.fpP ?? '', b.dataset.fpC ?? '');
    });
    $('fpBaselinesList')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null, u = el?.closest<HTMLElement>('[data-fp-u]'), d = el?.closest<HTMLElement>('[data-fp-d]');
      if (u) { baseId = u.dataset.fpU ?? ''; paintAll(); showToast('已设为基准'); }
      else if (d && isTauriRuntime()) {
        const id = d.dataset.fpD ?? '';
        void ipc.deleteFingerprintBaseline(id).then((n) => { bases = n; if (baseId === id) baseId = ''; paintAll(); showToast('已删除'); }).catch((err) => showToast(`删除失败：${formatIpcError(err)}`));
      }
    });
  };

  const ensureLoaded = async () => {
    bind();
    if (!loaded && isTauriRuntime()) {
      loaded = true;
      try { [eps, bases] = await Promise.all([ipc.discoverFingerprintEndpoints(), ipc.listFingerprintBaselines()]); } catch { eps = []; bases = []; }
    }
    paintAll();
  };

  return {
    render: (s) => { snap = s; bind(); if (!loaded) void ensureLoaded(); else paintAll(); },
    prefillModel: (m, p) => { const f = snap?.periods.all?.models?.find((k) => k.model.toLowerCase() === m.trim().toLowerCase()); pickModel(m, p ?? f?.provider, f?.client_id); },
    ensureLoaded,
  };
}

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

type Proto = 'openai' | 'anthropic' | 'gemini';
type RunReq = { epId: string; protocol: Proto; base_url: string; api_key: string | null; model: string };
type BatchItem = { label: string; report?: FingerprintReport; error?: string; req?: RunReq };

const VM: Record<string, [string, string]> = {
  verified: ['正品一致', 'ok'], collected: ['体检通过', 'ok'], drift: ['轻度漂移', 'warn'], warning: ['发现异常', 'warn'], mismatch: ['疑似套壳', 'err'],
};
const CAP: Record<string, [string, string]> = {
  pass: ['正常', 'ok'], verified_signed: ['满血签名', 'ok'], present_unsigned: ['无签名', 'info'], degraded_text: ['退化', 'warn'], stripped: ['被阉割', 'err'], not_applicable: ['标准', 'muted'], error: ['异常', 'err'],
};
const EP_CID: Record<string, string> = { 'local-claude-code': 'claude', 'local-codex': 'codex', 'local-zcode': 'zcode', 'local-ollama': 'ollama', 'local-lmstudio': 'lmstudio' };
const protoOf = (m: string, p?: string): Proto => /claude|anthropic/i.test(`${m} ${p ?? ''}`) ? 'anthropic' : /gemini|google/i.test(`${m} ${p ?? ''}`) ? 'gemini' : 'openai';
const urlOf = (p: string) => p === 'anthropic' ? 'https://api.anthropic.com' : p === 'gemini' ? 'https://generativelanguage.googleapis.com' : 'https://api.openai.com/v1';
const B = (attr: string, txt: string, cls = '') => `<button class="dash-mini-btn${cls}" ${attr}>${txt}</button>`;
const T = (cls: string, txt: string) => `<span class="fp-tg ${cls}">${x(txt)}</span>`;
const M = (k: string, v: string, s: string) => `<div class="fp-mt"><small>${k}</small><strong>${v}</strong><span>${s}</span></div>`;
const isLocalEngine = (e: DiscoveredEndpoint) => e.id === 'local-ollama' || e.id === 'local-lmstudio';
const iconOf = (e: DiscoveredEndpoint): string => {
  const hay = `${e.label} ${e.base_url} ${e.protocol}`.toLowerCase();
  if (/claude|anthropic/.test(hay)) return 'claude';
  if (/zhipu|bigmodel|glm|z\.ai|zcode/.test(hay)) return 'zcode';
  if (/minimax/.test(hay)) return 'minimax';
  if (/deepseek/.test(hay)) return 'deepseek';
  if (/gemini|google/.test(hay)) return 'gemini';
  if (/ollama/.test(hay)) return 'ollama';
  return e.protocol;
};

export function createFingerprintController(showToast: (msg: string) => void): FingerprintController {
  let loaded = false, probing = false, manual = false, bound = false;
  let title = '', baseId = '', mode: 'quick' | 'deep' = 'quick', activeIdx = 0;
  let eps: DiscoveredEndpoint[] = [], bases: FingerprintBaseline[] = [], batch: BatchItem[] = [];
  let report: FingerprintReport | null = null, snap: MonitorSnapshot | null = null;
  const resMap = new Map<string, FingerprintReport>();
  const epModelsMap = new Map<string, string[]>();
  const epSelectedModel = new Map<string, string>();
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;

  const localRunning = (e: DiscoveredEndpoint) => !!snap?.local_runtimes?.some((r) => r.running && e.id === `local-${r.id}`);
  const readyEps = () => eps.filter((e) => {
    const local = isLocalEngine(e);
    if (local && !localRunning(e) && e.source_label === '本地推理引擎') return false;
    if (e.has_key) return true;
    return local && localRunning(e);
  });
  const epFor = (cid: string, model?: string) => {
    const list = readyEps();
    const mLow = model?.trim().toLowerCase() ?? '';
    if (mLow) {
      const byModel = list.find((e) => (epModelsMap.get(e.id) ?? e.available_models ?? []).some((m) => m.toLowerCase() === mLow || m.toLowerCase().endsWith(`/${mLow}`) || mLow.endsWith(`/${m.toLowerCase()}`)));
      if (byModel) return byModel;
    }
    const cLow = cid.toLowerCase();
    return list.find((e) => EP_CID[e.id] === cLow || (cLow === 'zcode' && e.id.startsWith('zcode-prov-') && !e.is_local));
  };
  const bestModel = (e: DiscoveredEndpoint) => epSelectedModel.get(e.id) ?? e.available_models?.[0] ?? e.model_hint;
  const toggleManual = (o?: boolean) => {
    manual = o ?? !manual;
    $('fpWorkbench')?.classList.toggle('hidden', !manual);
    const b = $('fpManualToggle'); if (b) b.textContent = manual ? '收起手动 ▴' : '手动测中转站 ▾';
  };

  const fetchModelsFor = async (ep: DiscoveredEndpoint, silent = true): Promise<string[]> => {
    if (!isTauriRuntime()) return [];
    try {
      const res = await ipc.listFingerprintModels({ protocol: ep.protocol, base_url: ep.base_url, endpoint_id: ep.id, api_key: null });
      const models = res.models ?? [];
      if (models.length) {
        epModelsMap.set(ep.id, models);
        if (!epSelectedModel.get(ep.id)) epSelectedModel.set(ep.id, models[0]);
        ep.available_models = models;
      }
      if (!silent) showToast(models.length ? `拉取成功：共 ${models.length} 个可用模型` : res.warning || '该渠道暂未返回模型清单');
      return models;
    } catch (e) {
      if (!silent) showToast(`拉取失败：${formatIpcError(e)}`);
      return [];
    }
  };

  const refreshMissingModels = async () => {
    const targets = eps.filter((e) => !(e.is_local || isLocalEngine(e)) && e.has_key && !(epModelsMap.get(e.id)?.length));
    if (!targets.length) return;
    let any = false;
    await Promise.all(targets.map(async (e) => { if ((await fetchModelsFor(e, true)).length) any = true; }));
    if (any) paintAll();
  };

  const selHtml = (e: DiscoveredEndpoint) => {
    const models = epModelsMap.get(e.id) ?? [], cur = epSelectedModel.get(e.id) ?? '';
    if (!models.length) return `<select class="fp-csel" data-fp-sel="${x(e.id)}"><option value="">自动查询可用模型</option></select>`;
    return `<select class="fp-csel" data-fp-sel="${x(e.id)}">${models.map((m) => `<option value="${x(m)}"${m === cur ? ' selected' : ''}>${x(m)}</option>`).join('')}</select>`;
  };

  const paintAll = () => {
    const ready = readyEps(), sum = $('fpAutoSummary'), ab = $<HTMLButtonElement>('fpAutoAllBtn'), bar = $('fpChannelsBar');
    if (sum) {
      const tags = [...new Set(ready.map((e) => e.label.split(' ')[0]))].join('·');
      sum.textContent = ready.length ? `已识别 ${ready.length} 个可用渠道（${tags}），已自动拉取真实模型，点右侧一键验真` : '本机多为客户端账号托管；如需测中转站，点「手动测中转站」';
    }
    if (ab) { ab.disabled = probing; ab.textContent = probing ? '体检中…' : ready.length ? `⚡ 一键体检(${ready.length})` : '⚡ 测中转站'; }
    if (bar) {
      bar.classList.toggle('hidden', !ready.length);
      bar.innerHTML = ready.map((e) => {
        const local = e.is_local || isLocalEngine(e) || e.source_label === '本地推理引擎';
        return `<div class="fp-cp">${renderBrandIconHtml(iconOf(e), { size: 16 })}<div class="fp-ct"><strong>${x(e.label)}</strong><span>${local ? '本地网关' : '在线渠道'} · ${x(e.key_masked)}</span></div>${B(`data-fp-lm="${x(e.id)}"${probing ? ' disabled' : ''}`, '↻')}${B(`data-fp-ep="${x(e.id)}"${probing ? ' disabled' : ''}`, '验真')}${selHtml(e)}</div>`;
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
            const ep = epFor(m.client_id, m.model), r = resMap.get(m.model.toLowerCase());
            const [rl, rc] = r ? (VM[r.verdict] ?? VM.collected) : ep ? ['可自动测', 'ok'] : ['客户端托管', 'muted'];
            return `<div class="fp-ac"><div class="fp-ah"><span class="fp-an" title="${x(`${m.model} (${m.provider})`)}">${renderBrandIconHtml(m.model, { provider: m.provider, size: 18 })}<span>${x(m.model)}</span></span>${B(`data-fp-m="${x(m.model)}" data-fp-p="${x(m.provider)}" data-fp-c="${x(m.client_id)}"${probing ? ' disabled' : ''}`, ep ? '一键测' : '测中转')}</div><div class="fp-am">${x(getVendorLabel(m.client_id))} · ${x(formatCompactTokens(m.total_tokens))} · ${x(formatReadableMoneyFromUsd(m.cost_usd, snap!.currency, snap!.usd_to_cny))}</div><div class="fp-as"><span>速度 ${m.ms_per_1k_tokens != null ? `${Math.round(m.ms_per_1k_tokens)}ms/1k` : '—'}</span><span>缓存 ${hit}%</span>${T(rc, r ? `${rl} ${r.confidence_score}分` : rl)}</div></div>`;
          }).join('')
        : `<div class="fp-em">暂无本机模型记录，点「手动测中转站」验货。</div>`;
    }
    paintReport();
  };

  const copyReport = (r: FingerprintReport) => void navigator.clipboard?.writeText([`【智枢体检】${r.digest}`, `${r.headline} (${r.confidence_score}/100)`, `请求:${r.metadata.requested_model} | 返回:${r.metadata.returned_model ?? '未回显'}`, `线路:${r.metadata.channel_hint} | ${r.metadata.ttft_ms}ms`, ...r.findings.map((f) => `- ${f}`)].join('\n')).then(() => showToast('报告已复制'));

  const saveBaseline = async (r: FingerprintReport) => {
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    try {
      const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model || r.metadata.returned_model || '模型'} (${r.host_hint})`, r);
      bases = [s, ...bases.filter((b) => b.id !== s.id)]; baseId = s.id; paintAll(); showToast('已存为基准，下次体检自动比对');
    } catch (e) { showToast(`保存失败：${formatIpcError(e)}`); }
  };

  const bindReportActions = (r: FingerprintReport) => {
    const req = batch[activeIdx]?.req;
    $('fpDeepBtn')?.addEventListener('click', () => { if (req) void runOne({ ...req, mode: 'deep', title: `${req.model || r.metadata.requested_model} 深度复检` }); });
    $('fpSaveBaselineBtn')?.addEventListener('click', () => void saveBaseline(r));
    $('fpCopyBtn')?.addEventListener('click', () => copyReport(r));
  };

  const paintReport = () => {
    const host = $('fpReportHost'); if (!host) return;
    if (probing) { host.innerHTML = `<div class="fp-ld">正在自动体检「${x(title)}」… 核对回显、切词、工具/思考能力与回答特征（约 1~2 秒）</div>`; return; }
    const bHtml = batch.length > 1
      ? `<div class="fp-bs">${batch.map((it, i) => {
          const skipped = it.error === '本地服务未启动（已跳过）';
          const [t, c] = skipped ? ['已跳过', 'muted'] : it.error ? ['失败', 'err'] : it.report ? [`${(VM[it.report.verdict] ?? VM.collected)[0]} ${it.report.confidence_score}分`, (VM[it.report.verdict] ?? VM.collected)[1]] : ['待测', 'muted'];
          return `<button class="fp-ba2${i === activeIdx ? ' is-on' : ''}" data-fp-bi="${i}"><span>${x(it.label)}</span>${T(c, t)}</button>`;
        }).join('')}</div>`
      : '';
    const active = batch[activeIdx];
    const err = active?.error;
    if (err) {
      const isSkip = err === '本地服务未启动（已跳过）';
      host.innerHTML = `${bHtml}<div class="fp-vb is-${isSkip ? 'info' : 'err'}"><div class="fp-vm"><span class="fp-vp is-${isSkip ? 'info' : 'err'}">${isSkip ? '未启动' : '连接失败'}</span><strong class="fp-vt">${x(active.label)}</strong></div><span class="fp-kh">${x(err)}</span></div>`;
      return;
    }
    const r = report;
    if (!r) { host.innerHTML = `${bHtml}<div class="fp-em">点上方 <strong>「⚡ 一键体检」</strong> 或卡片 <strong>「验真」</strong>，先自动查真实模型再发极短测试题（不到 1 分钱）排查套壳、暗塞提示词与降智。</div>`; return; }
    const [vl, vc] = VM[r.verdict] ?? VM.collected;
    const capTag = (prefix: string, cap?: { status: string; detail: string }) => { if (!cap) return T('muted', `${prefix}:未测`); const [t, c] = CAP[cap.status] ?? [cap.status, 'muted']; return T(c, `${prefix}:${t}`); };
    const inj = r.metadata.prompt_injection_suspected, hiTok = r.tokenizer.hi_prompt_tokens;
    const injVal = inj ? `疑似暗塞提示词（Hi 占 ${hiTok ?? '—'} tok）` : `正常 · 无隐藏注入（Hi 仅 ${hiTok ?? '—'} tok）`;
    const injTag = inj ? T('warn', '疑似暗塞') : T('ok', '无注入');
    const speed = r.metadata.tok_per_sec != null ? ` · ${Math.round(r.metadata.tok_per_sec)} tok/s` : '';
    const cells = r.behavioral.map((c) => {
      const es = Object.entries(c.counts).sort((a, b) => b[1] - a[1]).slice(0, 4), tot = Math.max(1, c.samples);
      const bars = es.length ? es.map(([t, n]) => { const pct = Math.round((n / tot) * 100); return `<div class="fp-dr"><span class="fp-dt">${x(t)}</span><div class="fp-dk"><div class="fp-df" style="width:${pct}%"></div></div><span class="fp-dp">${pct}%</span></div>`; }).join('') : `<div class="fp-es">无采样</div>`;
      return `<div class="fp-cc"><div class="fp-ch"><span>${x(c.title)}</span><small>${c.jsd_vs_baseline != null ? `差异 ${c.jsd_vs_baseline.toFixed(3)}` : `熵 ${c.entropy_bits.toFixed(2)}`}</small></div><div class="fp-dl">${bars}</div></div>`;
    }).join('');
    const hdrs = r.metadata.headers_observed.length ? `<div class="fp-hs">${r.metadata.headers_observed.slice(0, 6).map((h) => `<span class="fp-hc" title="${x(h.value)}">${x(h.name)}: ${x(h.value.slice(0, 22))}</span>`).join('')}</div>` : '';
    const autoHint = r.metadata.auto_resolved_model ? `<div class="fp-auto-hint">已自动匹配该渠道真实可用模型：${x(r.metadata.auto_resolved_model)}</div>` : '';
    host.innerHTML = `${bHtml}<div class="fp-vb is-${vc}"><div class="fp-vm"><span class="fp-vp is-${vc}">${x(vl)} · ${r.confidence_score}分</span><strong class="fp-vt">${x(r.headline)}</strong></div><div class="fp-va">${r.mode === 'quick' && active?.req ? B('id="fpDeepBtn"', '深度复检') : ''}${B('id="fpSaveBaselineBtn"', '存为基准')}${B('id="fpCopyBtn"', '复制报告')}</div></div>${autoHint}<div class="fp-mg">${M('真实身份与线路', x(r.metadata.returned_model || '未回显'), `${x(r.metadata.channel_hint)} · 首字 ${r.metadata.ttft_ms}ms${speed}`)}${M('暗塞提示词检查', x(injVal), injTag)}${M('切词特征指纹', x(r.tokenizer.pure_delta_tokens != null ? `切词 Δ${r.tokenizer.pure_delta_tokens}` : '未返回切词数'), x(r.tokenizer.family_hint || '与官方切词差异越小越可信'))}${M('满血能力校验', `${capTag('工具', r.capabilities.tool_use)} ${capTag('思考', r.capabilities.thinking)} ${capTag('缓存', r.capabilities.prompt_cache)}`, `共测 ${r.total_requests} 题（${r.failed_requests} 失败）`)}${M('前后防降智对比', r.comparison ? `相似 ${r.comparison.similarity_pct}%` : '首次自动留档', r.comparison ? x(r.comparison.baseline_name) : '下次再测自动比对')}</div><ul class="fp-fn">${r.findings.map((f) => `<li>${x(f)}</li>`).join('')}</ul><details class="fp-det"><summary>专业技术取证（回答分布、响应头 · ${x(r.digest)}）</summary><div class="fp-cg">${cells}</div>${hdrs}</details>`;
    bindReportActions(r);
  };

  const autoSave = async (r: FingerprintReport) => {
    if (!isTauriRuntime() || r.failed_requests > 0 || !r.metadata.model_echo_match || r.verdict === 'mismatch') return;
    if (bases.some((b) => b.claimed_model.toLowerCase() === r.metadata.requested_model.toLowerCase() && b.host_hint.toLowerCase() === r.host_hint.toLowerCase())) return;
    try { const s = await ipc.saveFingerprintBaseline(`${r.metadata.requested_model} (${r.host_hint})`, r); bases = [s, ...bases.filter((b) => b.id !== s.id)]; } catch {}
  };

  const runOne = async (o: RunReq & { mode: 'quick' | 'deep'; title: string }) => {
    if (probing) return;
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    probing = true; title = o.title; batch = []; activeIdx = 0; report = null; paintAll();
    try {
      const r = await ipc.runModelFingerprint({ protocol: o.protocol, base_url: o.base_url, api_key: o.api_key, endpoint_id: o.epId || null, model: o.model, mode: o.mode, baseline_id: baseId || null });
      report = r; batch = [{ label: o.title, report: r, req: { epId: o.epId, protocol: o.protocol, base_url: o.base_url, api_key: o.api_key, model: o.model } }];
      resMap.set((r.metadata.returned_model || o.model || o.epId).toLowerCase(), r); await autoSave(r);
      showToast(`体检完成：${(VM[r.verdict] ?? VM.collected)[0]} (${r.confidence_score}分)`);
    } catch (e) { batch = [{ label: o.title, error: formatIpcError(e) }]; report = null; showToast(`体检失败：${formatIpcError(e)}`); }
    finally { probing = false; paintAll(); }
  };

  const friendlyError = (e: DiscoveredEndpoint, err: unknown) => {
    const msg = formatIpcError(err);
    const local = e.is_local || isLocalEngine(e);
    return local && /(ECONNREFUSED|refused|connect|连接|拒绝|127\.0\.0\.1|localhost|not running|未启动)/i.test(msg) ? '本地服务未启动（已跳过）' : msg;
  };

  const runAll = async () => {
    if (probing) return;
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    const ready = readyEps();
    if (!ready.length) { toggleManual(true); return showToast('暂无可用渠道，已展开手动测中转站'); }
    probing = true; batch = []; activeIdx = 0; report = null;
    for (const ep of ready) {
      const m = bestModel(ep) || '', lbl = `${ep.label.split(' ')[0]} · ${m || '自动识别模型'}`;
      title = lbl; paintAll();
      const req: RunReq = { epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m };
      try {
        const r = await ipc.runModelFingerprint({ protocol: ep.protocol, base_url: ep.base_url, api_key: null, endpoint_id: ep.id, model: m, mode: 'quick', baseline_id: null });
        batch.push({ label: lbl, report: r, req }); resMap.set((r.metadata.returned_model || m || ep.id).toLowerCase(), r); await autoSave(r);
      } catch (e) { batch.push({ label: lbl, error: friendlyError(ep, e), req }); }
    }
    const firstOk = batch.findIndex((b) => b.report);
    activeIdx = firstOk >= 0 ? firstOk : 0; report = batch[activeIdx]?.report ?? null;
    const okCount = batch.filter((b) => b.report).length;
    probing = false; paintAll(); showToast(`一键体检完成：${okCount}/${batch.length} 渠道通过`);
  };

  const fetchManualModels = async () => {
    if (!isTauriRuntime()) return showToast('需在桌面客户端运行');
    const p = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'openai';
    const base = $<HTMLInputElement>('fpBaseUrl')?.value.trim() || urlOf(p);
    const key = $<HTMLInputElement>('fpApiKey')?.value.trim() || null;
    try {
      const res = await ipc.listFingerprintModels({ protocol: p, base_url: base, api_key: key });
      const models = res.models ?? [];
      const dl = $('fpModelList');
      if (dl) dl.innerHTML = models.map((m) => `<option value="${x(m)}"></option>`).join('');
      const mod = $<HTMLInputElement>('fpModel');
      if (mod && !mod.value.trim() && models.length) mod.value = models[0];
      if (models.length) showToast(`拉取成功：共 ${models.length} 个可用模型`);
      else showToast(res.warning || '没有拉到模型，请检查网址与密钥是否正确');
    } catch (e) { showToast(`拉取失败：${formatIpcError(e)}`); }
  };

  const pickModel = (model: string, provider?: string, cid?: string) => {
    bind(); const clean = model.trim(); if (!clean) return;
    const ep = cid ? epFor(cid, clean) : undefined;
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
    $('fpFetchModelsBtn')?.addEventListener('click', () => void fetchManualModels());
    $('fpRunBtn')?.addEventListener('click', () => {
      const p = ($<HTMLSelectElement>('fpProtocol')?.value as Proto) || 'openai';
      const m = $<HTMLInputElement>('fpModel')?.value.trim() ?? '';
      void runOne({ epId: '', protocol: p, base_url: $<HTMLInputElement>('fpBaseUrl')?.value.trim() || urlOf(p), api_key: $<HTMLInputElement>('fpApiKey')?.value.trim() || null, model: m, mode, title: m || '手动体检（自动识别模型）' });
    });
    $('fpRediscoverBtn')?.addEventListener('click', () => { loaded = false; void ensureLoaded().then(() => showToast(`已重扫（可用 ${readyEps().length} 渠道）`)); });
    $('fpChannelsBar')?.addEventListener('change', (e) => {
      const sel = e.target instanceof Element ? e.target.closest<HTMLSelectElement>('[data-fp-sel]') : null; if (!sel) return;
      const id = sel.dataset.fpSel ?? ''; if (id) epSelectedModel.set(id, sel.value);
    });
    $('fpChannelsBar')?.addEventListener('click', (e) => {
      const el = e.target instanceof Element ? e.target : null;
      const lm = el?.closest<HTMLElement>('[data-fp-lm]');
      if (lm) { const ep = eps.find((k) => k.id === lm.dataset.fpLm); if (ep) void fetchModelsFor(ep, false).then(() => paintAll()); return; }
      const b = el?.closest<HTMLElement>('[data-fp-ep]'); if (!b) return;
      const ep = eps.find((k) => k.id === b.dataset.fpEp); if (!ep) return;
      const m = epSelectedModel.get(ep.id) ?? '';
      void runOne({ epId: ep.id, protocol: ep.protocol, base_url: ep.base_url, api_key: null, model: m, mode: 'quick', title: `${ep.label.split(' ')[0]} · ${m || '自动识别模型'}` });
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
      for (const e of eps) {
        if (e.available_models?.length) {
          epModelsMap.set(e.id, e.available_models);
          if (!epSelectedModel.get(e.id)) epSelectedModel.set(e.id, e.available_models[0]);
        }
      }
      void refreshMissingModels();
    }
    paintAll();
  };

  return {
    render: (s) => { snap = s; bind(); if (!loaded) void ensureLoaded(); else paintAll(); },
    prefillModel: (m, p) => { const f = snap?.periods.all?.models?.find((k) => k.model.toLowerCase() === m.trim().toLowerCase()); pickModel(m, p ?? f?.provider, f?.client_id); },
    ensureLoaded,
  };
}

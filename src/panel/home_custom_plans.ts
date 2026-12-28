import {
  askConfirm,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type CustomApiPlanAuthKind,
  type CustomApiPlanConfig,
  type CustomApiPlanMode,
  type CustomApiPlanUnit,
  type CustomApiPlanView,
  type CustomPlanDeleteSource,
  type CustomPlanTestResult,
} from '../shared/ipc.ts';
import { domBtn, domEl as mk, evOn } from '../shared/format.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { appStore, coreCtrl, failMsg, quotaStore, toast } from './ctx.ts';

const CP_PATHS = ['remaining_path', 'total_path', 'used_path', 'used_percent_path', 'reset_at_path', 'plan_name_path'] as const;
const LOCAL_CONSOLE_RE = /^http:\/\/(?:127\.0\.0\.1|localhost)(?::\d+)?(?:\/|$)/i;
export const OPENDESIGN_DASHBOARD_URL = 'https://open-design.ai/cloud/dashboard';
const normMode = (v: string): CustomApiPlanMode => (v === 'json' || v === 'browser_push' ? v : 'auto');
const normMethod = (v: string): 'GET' | 'POST' => (v === 'POST' ? 'POST' : 'GET');
const normAuth = (v: string): CustomApiPlanAuthKind => (v === 'header' || v === 'cookie' || v === 'none' ? v : 'bearer');
const normUnit = (v: string): CustomApiPlanUnit =>
  v === 'percent' || v === 'usd' || v === 'cny' || v === 'credits' || v === 'times' ? v : 'auto';

export function isSafeConsoleUrl(url: string | null | undefined): url is string {
  if (typeof url !== 'string') return false;
  const u = url.trim();
  if (!u || u.length > 512 || /[\s\u0000-\u001f\u007f]/.test(u)) return false;
  if (!/^https:\/\//i.test(u) && !LOCAL_CONSOLE_RE.test(u)) return false;
  try {
    const p = new URL(u);
    return Boolean(p.hostname) && !p.username && !p.password;
  } catch {
    return false;
  }
}

export type CustomPlanPresetId = 'siliconflow' | 'newapi';
export function applyCustomPlanPreset(preset: CustomPlanPresetId): {
  draft: CustomApiPlanConfig;
  urlPlaceholder: string;
  focus: 'secret' | 'url';
} {
  const draft = createEmptyCustomPlan();
  if (preset === 'siliconflow') {
    draft.label = '硅基流动';
    draft.endpoint_url = 'https://api.siliconflow.cn';
    draft.unit = 'cny';
    return { draft, urlPlaceholder: '', focus: 'secret' };
  }
  return { draft, urlPlaceholder: '填中转站网址（如 https://relay.example.com）', focus: 'url' };
}

export function createEmptyCustomPlan(): CustomApiPlanConfig {
  return {
    id: '', label: '', mode: 'auto', endpoint_url: '', http_method: 'GET', auth_kind: 'bearer',
    auth_header: null, extra_headers: {}, request_body: null, plan_name_path: null, used_path: null,
    remaining_path: null, total_path: null, used_percent_path: null, reset_at_path: null,
    window_label: null, unit: 'auto', scale_divisor: null, enabled: true,
  };
}

export function buildCustomPlanId(label: string, endpointUrl: string, existingIds?: ReadonlySet<string>): string {
  let host = '';
  try { if (endpointUrl.trim()) host = new URL(endpointUrl.trim()).hostname.replace(/^www\./, '').split('.')[0] ?? ''; } catch {}
  const raw = (label || host || 'custom').toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 34);
  const base = `plan-${raw || Date.now().toString(36)}`;
  if (!existingIds?.has(base)) return base;
  let i = 2;
  while (existingIds.has(`${base.slice(0, 44)}-${i}`)) i += 1;
  return `${base.slice(0, 44)}-${i}`;
}

export function applyTestResultToDraft(
  current: CustomApiPlanConfig,
  res: CustomPlanTestResult,
): { draft: CustomApiPlanConfig; autoSwitchedJson: boolean } {
  const next: CustomApiPlanConfig = { ...current, extra_headers: { ...current.extra_headers } };
  const d = res.parsed_draft;
  if (d) {
    if (!next.label.trim() && d.suggested_label) next.label = d.suggested_label;
    next.endpoint_url = d.endpoint_url;
    next.http_method = normMethod(d.http_method);
    next.auth_kind = normAuth(d.auth_kind);
    next.auth_header = d.auth_header;
    next.extra_headers = { ...d.extra_headers };
    next.request_body = d.request_body;
  }
  let autoSwitchedJson = false;
  const df = res.detected_fields;
  if (df) {
    for (const k of CP_PATHS) if (!next[k] && df[k]) next[k] = df[k];
    if (next.unit === 'auto' && df.unit && df.unit !== 'auto') next.unit = normUnit(df.unit);
    if (!res.ok && next.mode === 'auto' && (df.remaining_path || df.used_percent_path || (df.used_path && df.total_path))) {
      next.mode = 'json';
      autoSwitchedJson = true;
    }
  }
  return { draft: next, autoSwitchedJson };
}

export interface HomeCustomPlansController {
  openExternalSafe: (url: string) => Promise<void>;
  loadCustomPlans: () => Promise<void>;
  renderCustomPlansHost: (credsWrap: HTMLElement) => void;
  openCreateForm: () => void;
  pruneBrowserPushCache: (planId: string) => void;
}

export function createHomeCustomPlansController(
  deps: { renderLimitsCard: () => void },
): HomeCustomPlansController {
  let cpCache: CustomApiPlanView[] | null = null;
  let cpListState: 'loading' | 'ready' | 'error' = isTauriRuntime() ? 'loading' : 'ready';
  let cpListErr: string | null = null;
  let cpOpen = false;
  let cpGuideOpen = false;
  let cpUrlPh = '';
  let cpEdit: CustomApiPlanView | null = null;
  let cpDraft: CustomApiPlanConfig = createEmptyCustomPlan();
  let cpCurl = '';
  let cpSec = '';
  let cpClr = false;
  let cpBusy: 'test' | 'save' | 'del' | null = null;
  let cpTest: CustomPlanTestResult | null = null;
  let cpErr: string | null = null;
  let cpTBtn: HTMLButtonElement | null = null;
  let cpListEl: HTMLElement | null = null;
  let cpListSig = '';
  let cpGuideEl: HTMLElement | null = null;
  let cpFormHost: HTMLElement | null = null;
  let cpPwInput: HTMLInputElement | null = null;

  const openExternalSafe = async (url: string) => {
    if (!isSafeConsoleUrl(url)) return toast('控制台地址不安全');
    try { await ipc.openExternalUrl(url.trim()); }
    catch (err) { failMsg('打开控制台失败')(err); }
  };

  const loadCustomPlans = async () => {
    cpListState = 'loading'; cpListErr = null; cpRender(false);
    try { cpCache = await ipc.listCustomApiPlans(); cpListState = 'ready'; }
    catch (err) { cpCache = null; cpListState = 'error'; cpListErr = formatIpcError(err); }
    cpRender(false);
  };

  const syncPlanUi = () => { deps.renderLimitsCard(); void loadCustomPlans(); void coreCtrl.refresh().catch(() => {}); };

  const resetCp = (open: boolean, view: CustomApiPlanView | null = null) => {
    if (cpPwInput) cpPwInput.value = '';
    cpPwInput = null;
    cpOpen = open; cpEdit = view;
    cpDraft = view ? { ...view.plan, extra_headers: { ...view.plan.extra_headers } } : createEmptyCustomPlan();
    cpCurl = ''; cpSec = ''; cpClr = false; cpTest = null; cpErr = null; cpUrlPh = '';
    if (open || view) cpGuideOpen = false;
  };

  const runCp = async (kind: 'test' | 'save' | 'del', fn: () => Promise<void>) => {
    if (cpBusy) return;
    cpBusy = kind; cpErr = null; cpRender(true);
    try { await fn(); }
    catch (err) {
      const msg = formatIpcError(err);
      if (kind === 'del') toast(`删除失败：${msg}`); else cpErr = msg;
    } finally { cpBusy = null; cpRender(true); }
  };

  const cpRender = (withForm: boolean, focusField?: 'secret' | 'url') => {
    const busy = cpBusy !== null;
    if (cpTBtn) { cpTBtn.textContent = cpOpen ? '收起' : '+ 添加套餐'; cpTBtn.disabled = busy; }
    if (cpGuideEl) cpGuideEl.hidden = !cpGuideOpen;
    const views = cpCache ?? (!isTauriRuntime() ? (appStore.get()?.config.monitor?.custom_api_plans ?? []).map((plan) => ({ plan, has_secret: false })) : []);
    const nextCpListSig = `${cpListState}|${cpListErr ?? ''}|${busy ? '1' : '0'}|${views.map((v) => `${v.plan.id}:${v.plan.label}:${v.plan.mode}:${v.plan.auth_kind}:${v.has_secret ? '1' : '0'}`).join(',')}`;

    if (cpListEl && (nextCpListSig !== cpListSig || cpListEl.children.length === 0)) {
      cpListSig = nextCpListSig;
      cpListEl.replaceChildren();
      if (cpListState === 'loading' && !cpCache) {
        cpListEl.append(mk('div', 'muted small', '加载中…'));
      } else if (cpListState === 'error') {
        const box = mk('div', 'err-banner row-between small');
        box.append(mk('span', undefined, `加载失败：${cpListErr || '未知'}`), domBtn('micro-btn', '重试', () => void loadCustomPlans()));
        cpListEl.append(box);
      } else if (!views.length) {
        cpListEl.append(mk('div', 'muted small', '暂无自定义套餐'));
      } else {
        for (const view of views) {
          const { plan, has_secret } = view;
          const lb = plan.label || plan.id;
          const item = mk('div', 'limit-cred-item');
          const head = mk('div', 'limit-cred-head');
          const left = mk('div', 'bd-name');
          left.append(
            createBrandIconElement(plan.id, { label: lb, size: 16 }),
            mk('span', 'small bold', lb),
            mk('span', 'limit-status-tag', plan.mode === 'json' ? 'JSON' : plan.mode === 'browser_push' ? '网页同步' : '自动'),
          );
          const acts = mk('div', 'row-actions');
          acts.append(
            mk('span', `limit-status-tag${has_secret ? ' ok' : ''}`, plan.mode === 'browser_push' || plan.auth_kind === 'none' ? '免密' : has_secret ? '已存密' : '未存密'),
            domBtn('micro-btn', '编辑', () => { resetCp(true, view); cpRender(true); }, busy),
            domBtn('micro-btn', '删除', async () => {
              const delSource: CustomPlanDeleteSource = plan.mode === 'browser_push' ? 'browser_push' : 'custom_plan';
              const confirmMsg = delSource === 'browser_push' ? `停止本机接收并移除「${lb}」？` : `删除「${lb}」？`;
              if (await askConfirm(confirmMsg, '确认删除')) {
                await runCp('del', async () => {
                  const limits = await ipc.deleteCustomApiPlan(plan.id, { source: delSource });
                  quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
                  if (cpCache) {
                    cpCache = cpCache.filter((x) => !(x.plan.id === plan.id && (x.plan.mode === 'browser_push') === (delSource === 'browser_push')));
                  }
                  if (cpEdit?.plan.id === plan.id && (cpEdit.plan.mode === 'browser_push') === (delSource === 'browser_push')) {
                    resetCp(false);
                  }
                  toast(
                    delSource === 'browser_push'
                      ? `已移除「${lb}」并停止本机接收（等待网页桥确认停采，旧扩展请在扩展内解绑）`
                      : `已删除「${lb}」`,
                  );
                  syncPlanUi();
                });
              }
            }, busy),
          );
          head.append(left, acts);
          item.append(head);
          cpListEl.append(item);
        }
      }
    }

    if (!withForm || !cpFormHost) return;
    if (cpPwInput) cpPwInput.value = '';
    cpPwInput = null;
    cpFormHost.replaceChildren();
    if (!cpOpen) return;

    const cI = (k: 'label' | 'endpoint_url' | 'auth_header' | typeof CP_PATHS[number], ph: string) => {
      const el = mk('input');
      el.type = 'text'; el.value = cpDraft[k] ?? ''; el.placeholder = ph;
      evOn(el, 'input', () => {
        if (k === 'label' || k === 'endpoint_url') cpDraft[k] = el.value;
        else cpDraft[k] = el.value.trim() || null;
      });
      return el;
    };
    const cS = (k: 'mode' | 'http_method' | 'auth_kind' | 'unit', spec: string, rerender = false) => {
      const el = mk('select');
      for (const pair of spec.split(',')) {
        const [v, t] = pair.split(':');
        el.append(new Option(t, v));
      }
      el.value = cpDraft[k] || el.options[0]?.value || '';
      evOn(el, 'change', () => {
        if (k === 'mode') cpDraft.mode = normMode(el.value);
        else if (k === 'http_method') cpDraft.http_method = normMethod(el.value);
        else if (k === 'auth_kind') cpDraft.auth_kind = normAuth(el.value);
        else cpDraft.unit = normUnit(el.value);
        if (rerender) { cpErr = null; cpRender(true); }
      });
      return el;
    };

    const form = mk('fieldset');
    form.className = 'limit-cred-item cp-fs';
    form.disabled = busy;
    const area = mk('textarea');
    area.rows = 2; area.spellcheck = false; area.value = cpCurl;
    area.placeholder = '粘贴 F12 复制的 cURL 命令';
    evOn(area, 'input', () => { cpCurl = area.value; });
    const adv = mk('details', 'cp-adv');
    adv.open = Boolean(cpCurl.trim());
    adv.append(mk('summary', undefined, '进阶：粘贴网络请求（cURL）导入'), area);

    const r1 = mk('div', 'cp-grid');
    r1.append(cI('label', '名称'), cS('mode', 'auto:自动识别,json:JSON路径,browser_push:网页同步', true));
    const pushMode = cpDraft.mode === 'browser_push';
    const urlEl = cI('endpoint_url', pushMode ? '控制台 URL(可选)' : cpUrlPh || '查额 URL(https://...)');
    form.append(r1, urlEl);

    let pwEl: HTMLInputElement | null = null;
    if (!pushMode) {
      const r2 = mk('div', 'cp-grid');
      r2.append(cS('http_method', 'GET:GET,POST:POST'), cS('auth_kind', 'bearer:Bearer,header:Header,cookie:Cookie,none:无认证', true));
      form.append(r2);
      if (cpDraft.auth_kind === 'header') form.append(cI('auth_header', 'X-API-Key'));
      if (cpDraft.auth_kind !== 'none') {
        pwEl = mk('input');
        pwEl.type = 'password'; pwEl.value = cpSec;
        pwEl.placeholder = cpEdit?.has_secret ? '留空保留原密' : 'API Key / Cookie';
        evOn(pwEl, 'input', () => { cpSec = pwEl!.value; });
        cpPwInput = pwEl;
        form.append(pwEl);
      }
      if (cpEdit?.has_secret) {
        const lbl = mk('label', 'cp-chk small muted');
        const cb = mk('input'); cb.type = 'checkbox'; cb.checked = cpClr;
        evOn(cb, 'change', () => { cpClr = cb.checked; });
        lbl.append(cb, mk('span', undefined, '清空已存密钥'));
        form.append(lbl);
      }
    }

    if (cpDraft.mode === 'json') {
      const jg = mk('div', 'cp-grid');
      for (const k of CP_PATHS) jg.append(cI(k, k));
      form.append(jg, cS('unit', 'auto:自动,percent:%,usd:USD,cny:CNY,credits:积分,times:次数'));
    }
    form.append(adv);

    if (cpErr) form.append(mk('div', 'err-banner small', cpErr));
    if (cpTest) {
      const pv = mk('div', 'limit-cred-item');
      const ph = mk('div', 'row-between');
      ph.append(
        mk('span', `limit-status-tag ${cpTest.ok ? 'ok' : 'error'}`, cpTest.ok ? '试测成功' : '未识别'),
        mk('span', 'small muted', cpTest.status.plan_label || cpTest.status.label),
      );
      pv.append(ph);
      for (const w of cpTest.status.windows) {
        pv.append(mk('div', 'small', [w.label, `余 ${Math.round(w.remaining_percent)}%`, w.balance_text, w.reset_text].filter(Boolean).join(' · ')));
      }
      if (cpTest.raw_json_preview) {
        const det = mk('details');
        det.append(mk('summary', undefined, '脱敏 JSON'), mk('pre', 'code-box cp-json', cpTest.raw_json_preview));
        pv.append(det);
      }
      form.append(pv);
    }

    const runForm = (kind: 'test' | 'save') => {
      if (!isTauriRuntime()) return void ((cpErr = '仅桌面端可用'), cpRender(true));
      if (kind === 'test' && pushMode && !cpCurl.trim()) return void ((cpErr = '保存后扩展推送'), cpRender(true));
      if (!pushMode && !cpCurl.trim() && !cpDraft.endpoint_url.trim()) return void ((cpErr = '请填 URL 或 cURL'), cpRender(true));
      if (kind === 'save' && cpDraft.mode === 'json' && !CP_PATHS.slice(0, 4).some((k) => cpDraft[k])) {
        return void ((cpErr = '至少填一个额度路径'), cpRender(true));
      }
      void runCp(kind, async () => {
        if (kind === 'test') {
          const res = await ipc.testCustomApiPlan({ ...cpDraft, id: cpEdit?.plan.id || cpDraft.id || 'plan-preview' }, cpSec.trim() || null, cpCurl.trim() || null);
          cpTest = res;
          const applied = applyTestResultToDraft(cpDraft, res);
          cpDraft = applied.draft;
          if (applied.autoSwitchedJson) cpErr = '已填推荐路径，请试测';
          else if (!res.ok) cpErr = res.error_message || res.status.error_message || '未识别额度';
        } else {
          const id = cpEdit?.plan.id || buildCustomPlanId(cpDraft.label, cpDraft.endpoint_url, new Set(views.map((v) => v.plan.id)));
          const plan: CustomApiPlanConfig = { ...cpDraft, id, label: cpDraft.label.trim() || id.slice(5) };
          const limits = await ipc.saveCustomApiPlan(plan, cpSec.trim() || null, cpClr, cpCurl.trim() || null);
          quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
          resetCp(false);
          toast(`已保存「${plan.label}」`);
          syncPlanUi();
        }
      });
    };

    const acts = mk('div', 'row-actions');
    acts.append(
      domBtn('micro-btn', cpBusy === 'test' ? '检测中…' : '检测额度', () => runForm('test')),
      domBtn('btn-pri', cpBusy === 'save' ? '保存中…' : '加密保存', () => runForm('save')),
      domBtn('micro-btn', '取消', () => { resetCp(false); cpRender(true); }),
    );
    form.append(acts);
    cpFormHost.append(form);
    if (focusField === 'secret') pwEl?.focus?.();
    else if (focusField === 'url') urlEl.focus?.();
  };

  const renderCustomPlansHost = (credsWrap: HTMLElement) => {
    if (!cpListEl) {
      const sec = mk('div', 'settings-item');
      sec.id = 'custom-plans-section';
      sec.dataset.searchItem = 'monitor';
      const head = mk('div', 'row-between');
      cpTBtn = domBtn('micro-btn', '+ 添加套餐', () => { if (!cpBusy) { resetCp(!cpOpen); cpRender(true); } });
      head.append(mk('span', 'settings-item-label', '中转站与自定义套餐'), cpTBtn);
      const presets = mk('div', 'row-actions wrap');
      const pickPreset = (id: CustomPlanPresetId) => {
        if (cpBusy) return;
        const p = applyCustomPlanPreset(id);
        resetCp(true);
        cpDraft = p.draft;
        cpUrlPh = p.urlPlaceholder;
        cpRender(true, p.focus);
      };
      presets.append(
        domBtn('cc-preset-chip', '硅基流动', () => pickPreset('siliconflow')),
        domBtn('cc-preset-chip', 'New-API 中转站', () => pickPreset('newapi')),
        domBtn('cc-preset-chip', '网页控制台（免填）', () => {
          if (cpBusy) return;
          cpGuideOpen = !cpGuideOpen;
          if (cpGuideOpen && cpOpen) resetCp(false);
          cpRender(true);
        }),
      );
      const hint = mk('div', 'muted small', '网页控制台（OpenDesign / 火山方舟 / 阿里云百炼）打开后点网页桥扩展「自动同步此站」即可');
      cpListEl = mk('div', 'limit-creds-list');
      cpGuideEl = mk('div', 'limit-cred-item cp-guide');
      cpGuideEl.hidden = true;
      const openOdBtn = domBtn('micro-btn', '打开 OpenDesign 控制台', async () => {
        openOdBtn.disabled = true;
        try { await openExternalSafe(OPENDESIGN_DASHBOARD_URL); }
        finally { openOdBtn.disabled = false; }
      });
      const guideActs = mk('div', 'row-actions');
      guideActs.append(openOdBtn, domBtn('micro-btn', '收起', () => { cpGuideOpen = false; cpRender(false); }));
      cpGuideEl.append(
        mk('div', 'small bold', '2 步免填接入网页控制台（免贴请求命令）'),
        mk('div', 'small', '① 打开目标控制台网页'),
        mk('div', 'small', '② 点「智枢 · 网页桥」扩展的「自动同步此站」，自动定时更新'),
        guideActs,
      );
      cpFormHost = mk('div', 'limit-creds-list');
      sec.append(head, presets, hint, cpListEl, cpGuideEl, cpFormHost);
      const anchor = credsWrap.parentElement?.classList?.contains('settings-item') ? credsWrap.parentElement : credsWrap;
      anchor.after(sec);
    }
    cpRender(false);
  };

  const openCreateForm = () => {
    if (cpBusy) return;
    resetCp(true);
    cpRender(true, 'url');
  };

  const pruneBrowserPushCache = (planId: string) => {
    if (cpCache) {
      cpCache = cpCache.filter((x) => !(x.plan.id === planId && x.plan.mode === 'browser_push'));
    }
  };

  return { openExternalSafe, loadCustomPlans, renderCustomPlansHost, openCreateForm, pruneBrowserPushCache };
}

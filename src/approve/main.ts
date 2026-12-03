import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import { installBrandGuard } from '../shared/brand_guard.ts';
import type { AppearanceUpdatedPayload, ApprovalRequestPayload, RiskLevel } from '../shared/ipc.ts';
import { parseUnifiedDiffLines } from '../shared/diff.ts';

export function shouldAllowSessionCheckbox(riskLevel: RiskLevel, allowSessionGrant: boolean): boolean {
  return riskLevel !== 'Red' && allowSessionGrant;
}

export function resolveCommandEdit(original: string | null | undefined, draft: string): string | null {
  if (!original) return null;
  const t = draft.trim();
  return t && t !== original.trim() ? t : null;
}

const RISK_ZH: Record<RiskLevel, string> = { Green: '低危', Yellow: '常规确认', Red: '高危红线' };
const REASONS: readonly [RegExp, string][] = [
  [/standard|execution/i, '常规终端命令'],
  [/disk|boot/i, '高危磁盘/引导命令'],
  [/recursive|remove-item|rm -rf/i, '强制递归删除'],
  [/registry/i, '修改系统注册表'],
  [/defender|policy/i, '篡改防护策略'],
  [/power/i, '关机/重启'],
  [/remote script/i, '远程脚本管道'],
  [/encoded|obfusc/i, '加密混淆命令'],
  [/sensitive|credential|outside/i, '敏感/越界路径'],
];

const reasonZh = (detail: string, risk: RiskLevel) => {
  const raw = detail.match(/\((.+)\)\s*$/)?.[1]?.trim() ?? '';
  for (const [re, zh] of REASONS) if (re.test(raw)) return zh;
  return raw || (risk === 'Red' ? '触及安全红线' : '需确认后放行');
};

function initApproveUi(): void {
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T | null;
  const shell = $('approve-shell'), badge = $('risk-badge'), title = $('req-title'), meta = $('req-meta');
  const rChip = $('req-reason'), hint = $('req-hint'), detail = $('req-detail'), diffEl = $('req-diff');
  const editWrap = $('cmd-edit-wrap'), cmdEdit = $<HTMLTextAreaElement>('cmd-edit');
  const grantWrap = $('session-grant-wrap'), chkGrant = $<HTMLInputElement>('chk-session-grant');
  const cdLbl = $('countdown-label'), cdBar = $('countdown-bar');
  const btnAllow = $<HTMLButtonElement>('btn-allow'), btnTrust = $<HTMLButtonElement>('btn-trust');
  if (!badge || !title || !detail || !diffEl || !grantWrap || !chkGrant) return;

  let cur: ApprovalRequestPayload | null = null;
  let tid: number | null = null;
  const syncTheme = () => { void ipc.getAppState().then((s) => { document.documentElement.dataset.theme = s.theme === 'light' ? 'light' : 'dark'; }).catch(() => {}); };
  const stop = () => { if (tid !== null) { clearInterval(tid); tid = null; } };

  const syncEdit = () => {
    if (!cur || !btnAllow) return;
    const edited = resolveCommandEdit(cur.editable_command, cmdEdit?.value ?? '');
    btnAllow.textContent = edited ? '修改并放行' : '允许 (Y)';
    if (hint) hint.textContent = edited ? '已修改（单次放行）' : '可直接微调后放行';
    const can = !edited && shouldAllowSessionCheckbox(cur.risk_level, cur.allow_session_grant);
    grantWrap.hidden = !can;
    chkGrant.disabled = !can;
    if (!can) chkGrant.checked = false;
    if (btnTrust) btnTrust.hidden = !can;
  };

  const submit = (ok: boolean, trust = false) => {
    if (!cur) { if (!ok) void ipc.hideApproveWindow().catch(() => {}); return; }
    const req = cur;
    const edited = ok ? resolveCommandEdit(req.editable_command, cmdEdit?.value ?? '') : null;
    const can = !edited && shouldAllowSessionCheckbox(req.risk_level, req.allow_session_grant);
    const trustWs = ok && trust && can;
    cur = null;
    stop();
    void ipc.resolveApproval(req.id, ok, ok && can && (chkGrant.checked || trustWs), edited, trustWs).catch(() => {
      cur = req;
    });
  };

  const render = (req: ApprovalRequestPayload) => {
    if (cur?.id === req.id) return;
    stop();
    syncTheme();
    cur = req;
    if (shell) shell.dataset.risk = req.risk_level;
    badge.textContent = RISK_ZH[req.risk_level] ?? req.risk_level;
    badge.dataset.risk = req.risk_level;
    badge.className = `badge risk-${req.risk_level.toLowerCase()}`;
    title.textContent = req.title.replace(/\s*\[(Red|Yellow|Green)\]\s*$/i, '');

    const hasCmd = Boolean(req.editable_command);
    if (meta && rChip) { meta.hidden = !hasCmd; rChip.textContent = hasCmd ? reasonZh(req.detail, req.risk_level) : ''; }
    detail.hidden = hasCmd;
    detail.textContent = hasCmd ? '' : req.detail;
    if (editWrap && cmdEdit) { editWrap.hidden = !hasCmd; cmdEdit.value = req.editable_command ?? ''; }
    chkGrant.checked = false;
    syncEdit();

    diffEl.replaceChildren();
    diffEl.hidden = !req.diff_preview;
    if (req.diff_preview) {
      for (const l of parseUnifiedDiffLines(req.diff_preview)) {
        const d = document.createElement('div');
        d.className = `diff-line diff-${l.kind}`;
        d.textContent = l.text;
        diffEl.appendChild(d);
      }
    }

    const total = Math.max(1, req.timeout_secs || 120);
    let left = total;
    const paint = () => {
      if (cdLbl) cdLbl.textContent = `${left}s`;
      if (cdBar) cdBar.style.width = `${Math.max(0, (left / total) * 100)}%`;
    };
    paint();
    tid = window.setInterval(() => { if (--left <= 0) submit(false); else paint(); }, 1000);
  };

  cmdEdit?.addEventListener('input', syncEdit);
  btnAllow?.addEventListener('click', () => submit(true));
  btnTrust?.addEventListener('click', () => submit(true, true));
  $('btn-deny')?.addEventListener('click', () => submit(false));
  $('btn-close')?.addEventListener('click', () => submit(false));
  addEventListener('keydown', (e) => {
    if (!cur) return;
    if (e.key === 'Escape') { e.preventDefault(); return submit(false); }
    if (document.activeElement === cmdEdit) return;
    const k = e.key.toLowerCase();
    if (k === 'y') { e.preventDefault(); submit(true); }
    else if (k === 'a' && btnTrust && !btnTrust.hidden) { e.preventDefault(); submit(true, true); }
    else if (k === 'n') { e.preventDefault(); submit(false); }
  });
  syncTheme();
  addEventListener('beforeunload', stop);
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    document.documentElement.dataset.theme = p.theme === 'light' ? 'light' : 'dark';
  });
  void listenEvent<ApprovalRequestPayload>(TAURI_EVENTS.APPROVAL_REQUEST, render);
  void ipc.getPendingApproval().then((r) => { if (r) render(r); }).catch(() => {});
}

if (typeof document !== 'undefined') {
  const start = () => {
    installBrandGuard();
    initApproveUi();
  };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
  else start();
}

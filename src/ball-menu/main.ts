import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallMenuState } from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const $ = (id: string) => document.getElementById(id);

function fmtTokens(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return '0 tok';
  if (n >= 1_000_000_000) return `${(n / 1_000_000_000).toFixed(2)}B tok`;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 100_000_000 ? 0 : 1)}M tok`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(n >= 100_000 ? 0 : 1)}K tok`;
  return `${Math.round(n)} tok`;
}

function fmtMoney(costUsd: number, rate: number, currency: string): string {
  const isCny = currency === 'CNY';
  const sym = isCny ? '¥' : '$';
  const v = Math.max(0, Number.isFinite(costUsd) ? (isCny ? costUsd * Math.max(1, rate || 7.2) : costUsd) : 0);
  if (v >= 1000) return `${sym}${Math.round(v).toLocaleString('en-US')}`;
  if (v >= 100) return `${sym}${v.toFixed(1)}`;
  return `${sym}${v.toFixed(2)}`;
}

function fmtRate(ratePerMin: number): string {
  if (!Number.isFinite(ratePerMin) || ratePerMin <= 0) return '待机';
  if (ratePerMin >= 1_000_000) return `● ${(ratePerMin / 1_000_000).toFixed(1)}M/分`;
  if (ratePerMin >= 1_000) return `● ${(ratePerMin / 1_000).toFixed(1)}K/分`;
  return `● ${Math.round(ratePerMin)}/分`;
}

function renderState(st: BallMenuState): void {
  applyAppearanceToDocument(st.appearance, st.theme, document);

  const lblEl = $('bmGlanceLabel');
  if (lblEl) {
    if (st.daily_budget_amount > 0) {
      const fx = Math.max(1, st.usd_to_cny || 7.2);
      const spent = st.daily_budget_currency === 'CNY' ? st.today_cost_usd * fx : st.today_cost_usd;
      const pct = Math.min(999, Math.round((spent / st.daily_budget_amount) * 100));
      lblEl.textContent = `今日 · 日预算 ${pct}%`;
    } else if (st.avg_7d_tokens > 0) {
      const pct = Math.min(999, Math.round((st.today_tokens / st.avg_7d_tokens) * 100));
      lblEl.textContent = `今日 · 近7日均 ${pct}%`;
    } else {
      lblEl.textContent = '今日消耗';
    }
  }

  const costEl = $('bmTodayCost');
  if (costEl) costEl.textContent = fmtMoney(st.today_cost_usd, st.usd_to_cny, st.currency);

  const tokEl = $('bmTodayTok');
  if (tokEl) tokEl.textContent = fmtTokens(st.today_tokens);

  const rateEl = $('bmRateBadge');
  if (rateEl) {
    const live = Number.isFinite(st.live_rate_tok_per_min) && st.live_rate_tok_per_min > 0;
    rateEl.textContent = fmtRate(st.live_rate_tok_per_min);
    rateEl.classList.toggle('is-live', live);
  }
}

function init(): void {
  document.querySelectorAll<HTMLButtonElement>('[data-action]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const act = btn.dataset.action;
      if (act) void ipc.runBallMenuAction(act);
    });
  });

  window.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') void ipc.runBallMenuAction('__close__');
  });
  window.addEventListener('contextmenu', (e) => e.preventDefault());

  void listenEvent<BallMenuState>(TAURI_EVENTS.BALL_MENU_OPEN, renderState);
  void listenEvent<AppearanceUpdatedPayload>(TAURI_EVENTS.APPEARANCE_UPDATED, (p) => {
    applyAppearanceToDocument(p.appearance, p.theme, document);
  });

  void ipc.getBallMenuState().then(renderState).catch(() => {});
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', init);
} else {
  init();
}

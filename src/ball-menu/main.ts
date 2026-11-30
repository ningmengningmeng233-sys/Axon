import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallMenuState } from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const $ = (id: string) => document.getElementById(id);

function renderState(st: BallMenuState): void {
  applyAppearanceToDocument(st.appearance, st.theme, document);

  const tunnelLabel = $('bmTunnelLabel');
  if (tunnelLabel) tunnelLabel.textContent = st.tunnel_running ? '停止桥接隧道' : '启动桥接隧道';
  $('bmTunnelDot')?.classList.toggle('is-on', st.tunnel_running);

  const wdPill = $('bmWatchdogPill');
  if (wdPill) {
    wdPill.textContent = st.task_watchdog_enabled ? '开' : '关';
    wdPill.classList.toggle('is-on', st.task_watchdog_enabled);
  }

  const killLabel = $('bmKillLabel');
  if (killLabel) killLabel.textContent = st.kill_switched ? '解除熔断' : '熔断';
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
  window.addEventListener('blur', () => {
    void ipc.runBallMenuAction('__close__');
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

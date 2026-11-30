import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallMenuState } from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const $ = (id: string) => document.getElementById(id);

function renderState(st: BallMenuState): void {
  applyAppearanceToDocument(st.appearance, st.theme, document);

  const wdPill = $('bmWatchdogPill');
  if (wdPill) {
    wdPill.textContent = st.task_watchdog_enabled ? '开' : '关';
    wdPill.classList.toggle('is-on', st.task_watchdog_enabled);
  }

  const avoidPill = $('bmAvoidPill');
  if (avoidPill) {
    avoidPill.textContent = st.smart_avoid ? '开' : '关';
    avoidPill.classList.toggle('is-on', st.smart_avoid);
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

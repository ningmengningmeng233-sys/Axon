import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallMenuState } from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const SKINS: ReadonlyArray<{ id: string; short: string; label: string }> = [
  { id: 'prism', short: '光棱', label: '黑曜光棱' },
  { id: 'galaxy', short: '星河', label: '微缩星河' },
  { id: 'bridge', short: '极光', label: '彗星极光' },
  { id: 'plasma', short: '离子', label: '离子脉冲' },
  { id: 'glass', short: '琉璃', label: '琉璃液珠' },
  { id: 'caustic', short: '焦散', label: '水波焦散' },
  { id: 'light', short: '虹彩', label: '钛金虹彩' },
];

const $ = (id: string) => document.getElementById(id);

function renderState(st: BallMenuState): void {
  applyAppearanceToDocument(st.appearance, st.theme, document);

  const bridgePill = $('bmBridgePill');
  if (bridgePill) {
    const on = Boolean(st.tunnel_running && st.tunnel_endpoint);
    bridgePill.textContent = on ? '在线' : '未启';
    bridgePill.classList.toggle('is-on', on);
  }

  const tunnelLabel = $('bmTunnelLabel');
  if (tunnelLabel) tunnelLabel.textContent = st.tunnel_running ? '停止智枢隧道' : '启动智枢隧道';
  $('bmTunnelDot')?.classList.toggle('is-on', st.tunnel_running);

  const wdPill = $('bmWatchdogPill');
  if (wdPill) {
    wdPill.textContent = st.task_watchdog_enabled ? (st.task_watchdog_sound ? '开·有声' : '开·静音') : '已关';
    wdPill.classList.toggle('is-on', st.task_watchdog_enabled);
  }

  const killLabel = $('bmKillLabel');
  if (killLabel) killLabel.textContent = st.kill_switched ? '解除熔断保护' : '一键熔断';

  const curSkin = SKINS.find((s) => s.id === st.skin) ?? SKINS[0];
  const skinName = $('bmSkinName');
  if (skinName) skinName.textContent = curSkin.label;

  const row = $('bmSkinRow');
  if (row) {
    row.replaceChildren();
    for (const s of SKINS) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = `bm-skin-chip${s.id === st.skin ? ' active' : ''}`;
      btn.title = s.label;
      btn.textContent = s.short;
      btn.addEventListener('click', () => {
        void ipc.runBallMenuAction(`skin:${s.id}`);
      });
      row.appendChild(btn);
    }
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

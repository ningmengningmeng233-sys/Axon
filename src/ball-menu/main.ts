import { ipc, listenEvent, TAURI_EVENTS } from '../shared/ipc.ts';
import type { AppearanceUpdatedPayload, BallMenuState } from '../shared/ipc.ts';
import { applyAppearanceToDocument } from '../shared/themes.ts';

const SKINS: ReadonlyArray<{ id: string; label: string; bg: string }> = [
  { id: 'prism', label: '黑曜光棱', bg: 'radial-gradient(circle at 35% 30%, #dbeafe, #669df6 52%, #11131a 100%)' },
  { id: 'galaxy', label: '微缩星河', bg: 'radial-gradient(circle at 35% 30%, #fde68a, #d97757 55%, #191310 100%)' },
  { id: 'bridge', label: '彗星极光', bg: 'radial-gradient(circle at 35% 30%, #a5f3fc, #38bdf8 55%, #0f172a 100%)' },
  { id: 'plasma', label: '离子脉冲', bg: 'radial-gradient(circle at 35% 30%, #e9d5ff, #8b5cf6 55%, #141026 100%)' },
  { id: 'glass', label: '琉璃液珠', bg: 'radial-gradient(circle at 35% 30%, #eef5fb, #6ee7b7 55%, #132226 100%)' },
  { id: 'caustic', label: '水波焦散', bg: 'radial-gradient(circle at 35% 30%, #bae6fd, #0ea5e9 55%, #0c1b2a 100%)' },
  { id: 'light', label: '钛金虹彩', bg: 'radial-gradient(circle at 35% 30%, #ffffff, #93c5fd 55%, #cbd5e1 100%)' },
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
  if (killLabel) killLabel.textContent = st.kill_switched ? '解除熔断保护' : '一键熔断 (Kill Switch)';

  const curSkin = SKINS.find((s) => s.id === st.skin) ?? SKINS[0];
  const skinName = $('bmSkinName');
  if (skinName) skinName.textContent = curSkin.label;

  const row = $('bmSkinRow');
  if (row) {
    row.replaceChildren();
    for (const s of SKINS) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = `bm-skin-dot${s.id === st.skin ? ' active' : ''}`;
      btn.title = s.label;
      btn.style.background = s.bg;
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

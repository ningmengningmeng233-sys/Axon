import { invoke } from '@tauri-apps/api/core';

type RawPhysPos = { x: number; y: number } | { Physical: { x: number; y: number } };
type RawPhysSize = { width: number; height: number } | { Physical: { width: number; height: number } };
type RawMonitor = { scaleFactor: number; workArea: { position: RawPhysPos; size: RawPhysSize } };

const currentWinLabel = (): string =>
  (window as unknown as { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } } })
    .__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? 'main';

export const tauriWin = {
  isMaximized: () => invoke<boolean>('plugin:window|is_maximized', { label: currentWinLabel() }),
  maximize: () => invoke<void>('plugin:window|maximize', { label: currentWinLabel() }),
  unmaximize: () => invoke<void>('plugin:window|unmaximize', { label: currentWinLabel() }),
  minimize: () => invoke<void>('plugin:window|minimize', { label: currentWinLabel() }),
  outerPosition: () => invoke<RawPhysPos>('plugin:window|outer_position', { label: currentWinLabel() }),
  outerSize: () => invoke<RawPhysSize>('plugin:window|outer_size', { label: currentWinLabel() }),
  setLogicalPosition: (x: number, y: number) =>
    invoke<void>('plugin:window|set_position', { label: currentWinLabel(), value: { Logical: { x, y } } }),
  setLogicalSize: (width: number, height: number) =>
    invoke<void>('plugin:window|set_size', { label: currentWinLabel(), value: { Logical: { width, height } } }),
  currentMonitor: () => invoke<RawMonitor | null>('plugin:window|current_monitor'),
  toLogicalPos: (p: RawPhysPos, scale: number) => {
    const raw = 'Physical' in p ? p.Physical : p;
    return { x: raw.x / scale, y: raw.y / scale };
  },
  toLogicalSize: (s: RawPhysSize, scale: number) => {
    const raw = 'Physical' in s ? s.Physical : s;
    return { width: raw.width / scale, height: raw.height / scale };
  },
};

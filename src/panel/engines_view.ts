import {
  formatIpcError,
  ipc,
  isTauriRuntime,
  type EngineCenterSnapshot,
  type EngineStatusItem,
} from '../shared/ipc.ts';

export interface EngineCenterHandlers {
  onRefresh: () => void;
  onExportBundle: () => void;
  onUpgrade: (engineId: string) => void;
  onDismissCrash: () => void;
}

export interface EnginesCenterController {
  refresh: (force?: boolean) => Promise<void>;
  getSnapshot: () => EngineCenterSnapshot | null;
}

export function formatCrashTime(tsMs: number): string {
  if (!Number.isFinite(tsMs) || tsMs <= 0) return '最近';
  const d = new Date(tsMs);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function engineStatusMeta(item: EngineStatusItem): { label: string; tone: 'ok' | 'warn' | 'idle' } {
  if (item.status === 'up_to_date') return { label: '已最新', tone: 'ok' };
  if (item.status === 'outdated') return { label: '可升级', tone: 'warn' };
  if (item.status === 'not_installed') return { label: '未安装', tone: 'idle' };
  return { label: '未知', tone: 'idle' };
}

function sourceLabel(src: string): string {
  if (src === 'portable') return '便携目录';
  if (src === 'managed') return '托管目录';
  if (src === 'path') return '系统 PATH';
  return '按需下载';
}

function fmtVer(v: string | null | undefined): string {
  const s = (v ?? '').trim();
  if (!s) return '?';
  return /^[vV]/.test(s) ? s : `v${s}`;
}

function el(doc: Document, tag: string, cls?: string, text?: string): HTMLElement {
  const node = doc.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

export function renderEngineCenter(
  host: HTMLElement,
  snap: EngineCenterSnapshot | null,
  state: { loading?: boolean; busyId?: string | null; error?: string | null },
  handlers: EngineCenterHandlers,
): void {
  const doc = host.ownerDocument ?? document;
  host.replaceChildren();

  const head = el(doc, 'div', 'eng-head');
  const titleWrap = el(doc, 'div', 'eng-title-wrap');
  titleWrap.append(el(doc, 'span', 'settings-item-label', '内置引擎版本中心'));
  const badgeText = state.loading
    ? '检查中…'
    : !snap
      ? '待检查'
      : snap.outdated_count > 0
        ? `${snap.outdated_count} 项可升级`
        : '全部最新';
  const badgeTone = !snap || state.loading ? 'idle' : snap.outdated_count > 0 ? 'warn' : 'ok';
  titleWrap.append(el(doc, 'span', `eng-pill is-${badgeTone}`, badgeText));

  const acts = el(doc, 'div', 'eng-acts');
  const btnRefresh = el(doc, 'button', 'micro-btn', '刷新') as HTMLButtonElement;
  btnRefresh.type = 'button';
  btnRefresh.disabled = Boolean(state.loading);
  btnRefresh.dataset.engAct = 'refresh';
  btnRefresh.addEventListener('click', handlers.onRefresh);

  const btnExport = el(doc, 'button', 'micro-btn', '导出诊断包') as HTMLButtonElement;
  btnExport.type = 'button';
  btnExport.dataset.engAct = 'export';
  btnExport.addEventListener('click', handlers.onExportBundle);

  acts.append(btnRefresh, btnExport);
  head.append(titleWrap, acts);
  host.append(head);

  if (snap?.last_crash) {
    const crash = snap.last_crash;
    const bar = el(doc, 'div', 'eng-crash-bar');
    const info = el(doc, 'div', 'eng-crash-info');
    info.append(
      el(doc, 'div', 'eng-crash-title', `上次异常记录 · ${formatCrashTime(crash.ts_unix_ms)}`),
      el(doc, 'div', 'eng-crash-msg', `${crash.location} · ${crash.message}`.slice(0, 120)),
    );
    const cActs = el(doc, 'div', 'eng-acts');
    const btnDiag = el(doc, 'button', 'micro-btn', '导出排障包') as HTMLButtonElement;
    btnDiag.type = 'button';
    btnDiag.dataset.engAct = 'export';
    btnDiag.addEventListener('click', handlers.onExportBundle);
    const btnDismiss = el(doc, 'button', 'micro-btn', '知道了') as HTMLButtonElement;
    btnDismiss.type = 'button';
    btnDismiss.dataset.engAct = 'dismiss-crash';
    btnDismiss.addEventListener('click', handlers.onDismissCrash);
    cActs.append(btnDiag, btnDismiss);
    bar.append(info, cActs);
    host.append(bar);
  }

  if (state.error) {
    host.append(el(doc, 'div', 'eng-note', state.error));
    return;
  }
  if (!snap) {
    host.append(el(doc, 'div', 'eng-note', state.loading ? '正在扫描内置引擎与校验状态…' : '点击「刷新」检测 4 个核心引擎版本'));
    return;
  }

  const list = el(doc, 'div', 'eng-list');
  for (const item of snap.engines) {
    const row = el(doc, 'div', 'eng-row');
    row.dataset.engineId = item.id;
    const meta = engineStatusMeta(item);
    const dot = el(doc, 'span', `eng-dot is-${meta.tone}`);
    dot.setAttribute('aria-hidden', 'true');

    const body = el(doc, 'div', 'eng-meta');
    const top = el(doc, 'div', 'eng-row-top');
    top.append(el(doc, 'span', 'eng-name', item.name), el(doc, 'span', 'eng-role', item.role));

    const verParts: string[] = [];
    if (item.installed) {
      verParts.push(
        item.status === 'outdated'
          ? `${fmtVer(item.installed_version)} → ${fmtVer(item.pinned_version)}`
          : fmtVer(item.installed_version ?? item.pinned_version),
      );
      verParts.push(sourceLabel(item.source));
      if (item.sha256_verified) verParts.push('SHA-256 ✓');
    } else {
      verParts.push(`未安装 · 锁定 ${fmtVer(item.pinned_version)}`);
    }
    const ver = el(doc, 'div', 'eng-ver', verParts.join(' · '));
    ver.title = item.note;
    body.append(top, ver);

    const right = el(doc, 'div', 'eng-row-right');
    if (item.can_upgrade && item.status !== 'up_to_date') {
      const busy = state.busyId === item.id;
      const btn = el(
        doc,
        'button',
        'micro-btn eng-up-btn',
        busy ? '更新中…' : item.installed ? '一键升级' : '校验下载',
      ) as HTMLButtonElement;
      btn.type = 'button';
      btn.disabled = Boolean(state.busyId);
      btn.dataset.engUpgrade = item.id;
      btn.addEventListener('click', () => handlers.onUpgrade(item.id));
      right.append(btn);
    } else {
      right.append(el(doc, 'span', `eng-pill is-${meta.tone}`, meta.label));
    }

    row.append(dot, body, right);
    list.append(row);
  }
  host.append(list);
}

export function createEnginesCenterController(
  host: HTMLElement,
  deps: {
    showToast: (msg: string) => void;
    getNetDiagNote?: () => string | null;
    onExportBundle?: () => Promise<void>;
    onSnapshot?: (snap: EngineCenterSnapshot) => void;
  },
): EnginesCenterController {
  let snap: EngineCenterSnapshot | null = null;
  let loading = false;
  let busyId: string | null = null;
  let error: string | null = null;
  let lastFetchMs = 0;

  const paint = () => {
    renderEngineCenter(host, snap, { loading, busyId, error }, {
      onRefresh: () => void refresh(true),
      onExportBundle: () => {
        if (deps.onExportBundle) {
          void deps.onExportBundle();
          return;
        }
        if (!isTauriRuntime()) {
          deps.showToast('仅桌面端支持导出脱敏诊断包');
          return;
        }
        void ipc
          .exportDiagnosticBundle(deps.getNetDiagNote?.() ?? null)
          .then((res) => {
            const kb = Math.max(1, Math.round(res.size_bytes / 1024));
            deps.showToast(`已导出诊断包 ${res.filename}（${kb} KB），已在文件夹中定位`);
          })
          .catch((err) => deps.showToast(`导出诊断包失败：${formatIpcError(err)}`));
      },
      onUpgrade: (engineId) => {
        if (!isTauriRuntime()) {
          deps.showToast('仅桌面端支持校验升级内置引擎');
          return;
        }
        if (busyId) return;
        busyId = engineId;
        paint();
        void ipc
          .upgradeEngineBinary(engineId)
          .then((updated) => {
            deps.showToast(`${updated.name} 已更新至 v${updated.installed_version ?? updated.pinned_version}`);
            return refresh(true);
          })
          .catch((err) => {
            deps.showToast(`升级失败：${formatIpcError(err)}`);
          })
          .finally(() => {
            busyId = null;
            paint();
          });
      },
      onDismissCrash: () => {
        if (!isTauriRuntime()) return;
        void ipc
          .dismissLastCrash()
          .then(() => {
            if (snap) snap = { ...snap, last_crash: null };
            paint();
            deps.showToast('已确认并清除上次异常提示');
          })
          .catch((err) => deps.showToast(`清除异常记录失败：${formatIpcError(err)}`));
      },
    });
  };

  const refresh = async (force = false) => {
    if (loading) return;
    if (!force && snap && Date.now() - lastFetchMs < 30_000) {
      paint();
      return;
    }
    if (!isTauriRuntime()) {
      error = '仅桌面端支持扫描内置引擎与一键校验升级';
      paint();
      return;
    }
    loading = true;
    error = null;
    paint();
    try {
      snap = await ipc.getEngineVersions();
      lastFetchMs = Date.now();
      deps.onSnapshot?.(snap);
    } catch (err) {
      error = `读取引擎状态失败：${formatIpcError(err)}`;
    } finally {
      loading = false;
      paint();
    }
  };

  paint();
  return { refresh, getSnapshot: () => snap };
}

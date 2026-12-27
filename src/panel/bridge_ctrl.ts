import {
  askConfirm,
  extractErrorParts,
  ipc,
  isTauriRuntime,
  writeClipboardText,
  type AppStateSnapshot,
  type ProxyMode,
  type RemoteConfigState,
  type SaveSettingsPayload,
  type TunnelKind,
  type TunnelState,
} from '../shared/ipc.ts';
import { attachHoldToConfirm, flashCopySuccess } from '../shared/ui_moments.ts';
import { basenameOfPath, byId, domEl as mk, evOn, formatCompactPath, setAttr } from '../shared/format.ts';
import {
  buildUniversalCopyPayload,
  completeWorkspaceSwitch,
  formatCloudConnectedBanner,
  formatTunnelRetryStatus,
  formatVersionBlockText,
  formatVersionUpdateText,
  isLocalFallbackState,
  isSafeHttpUrl,
  shouldShowUpdateBanner,
  splitMcpEndpointAndToken,
  tunnelRetryDelaySeconds,
} from './logic.ts';
import {
  appStore,
  buttonById,
  CH_META,
  coreCtrl,
  DISMISSED_VER_KEY,
  fail,
  failMsg,
  inputById,
  isCopyMode,
  isTunnelKind,
  mkBtn,
  mkBusyBtn,
  onClick,
  registerBridgeCtrl,
  renderTechErrorBox,
  routerCtrl,
  selectById,
  setChk,
  setHid,
  settingsCtrl,
  setTxt,
  toast,
  type PanelCtx,
} from './ctx.ts';

const CUSTOM_PROXY_OPT_VAL = 'custom';
const CUSTOM_PROXY_OPT_LABEL = '自定义代理（配置中保留）';

export function isCustomProxyMode(mode: ProxyMode | null | undefined): mode is { custom: string } {
  return typeof mode === 'object' && mode !== null && 'custom' in mode && typeof mode.custom === 'string';
}

export function syncProxyModeSelect(sel: HTMLSelectElement | null, mode: ProxyMode | null | undefined): void {
  if (!sel) return;
  let customOpt: Element | null = null;
  for (const child of Array.from(sel.children)) {
    if (child.tagName === 'OPTION' && child.getAttribute('value') === CUSTOM_PROXY_OPT_VAL) {
      customOpt = child;
      break;
    }
  }
  if (isCustomProxyMode(mode)) {
    if (!customOpt) {
      const opt = mk('option', undefined, CUSTOM_PROXY_OPT_LABEL);
      opt.value = CUSTOM_PROXY_OPT_VAL;
      setAttr(opt, 'value', CUSTOM_PROXY_OPT_VAL);
      opt.dataset.customProxyOpt = '1';
      sel.append(opt);
    }
    sel.value = CUSTOM_PROXY_OPT_VAL;
  } else {
    customOpt?.remove();
    if (mode === 'auto' || mode === 'direct' || mode === 'system') {
      sel.value = mode;
    }
  }
}

export function resolveProxyModeForSave(
  selectValue: string | undefined,
  currentMode: ProxyMode | null | undefined,
): ProxyMode | undefined {
  if (selectValue === 'auto' || selectValue === 'direct' || selectValue === 'system') {
    return selectValue;
  }
  if (isCustomProxyMode(currentMode)) {
    return { custom: currentMode.custom };
  }
  if (currentMode === 'auto' || currentMode === 'direct' || currentMode === 'system') {
    return currentMode;
  }
  return selectValue === CUSTOM_PROXY_OPT_VAL ? undefined : 'auto';
}

export function bindExtraWorkspaces(
  addButton: HTMLButtonElement | null,
  bar: HTMLElement | null,
  refreshState: () => Promise<void>,
  showToast: (msg: string) => void,
  failMsg: (prefix: string) => (err: unknown) => void,
) {
  const change = async (button: HTMLButtonElement, path?: string) => {
    if (button.disabled) return;
    button.disabled = true;
    try {
      if (path === undefined) {
        if (!(await ipc.addWorkspaceFolder())) return;
        showToast('已添加同时授权目录（连接地址不变）');
      } else {
        await ipc.removeWorkspaceFolder(path);
        showToast('已移除授权目录');
      }
      await refreshState().catch(failMsg('刷新目录失败'));
    } catch (err) {
      failMsg(path === undefined ? '添加目录失败' : '移除目录失败')(err);
    } finally {
      button.disabled = false;
    }
  };
  if (addButton) evOn(addButton, 'click', () => change(addButton));

  let displayed: readonly string[] = [];
  return (paths: readonly string[] = []) => {
    if (!bar || (paths.length === displayed.length && paths.every((p, i) => p === displayed[i]))) return;
    displayed = paths;
    bar.hidden = paths.length === 0;
    bar.replaceChildren();
    if (bar.hidden) return;
    bar.append(mk('span', 'ws-extra-label', '同时授权：'));
    for (const path of paths) {
      const chip = mk('span', 'ws-exc-chip');
      chip.title = path;
      const remove = mkBtn('ws-exc-revoke', '×');
      setAttr(remove, 'aria-label', `移除授权目录 ${path}`);
      evOn(remove, 'click', () => change(remove, path));
      chip.append(mk('span', 'ws-exc-text', basenameOfPath(path)), remove);
      bar.append(chip);
    }
  };
}

function getDismissedVer(): string | null {
  try {
    return localStorage.getItem(DISMISSED_VER_KEY);
  } catch {
    return null;
  }
}

function setDismissedVer(ver: string): void {
  try {
    localStorage.setItem(DISMISSED_VER_KEY, ver);
  } catch {}
}

export function initBridgeCtrl(ctx: PanelCtx): void {
  const { s } = ctx;
  const chQuickMenu = byId('ch-quick-menu');
  const statusPillBtn = buttonById('status-latency-pill');
  const wsSelectMenu = byId('ws-select-menu');
  const btnTunnelToggle = buttonById('btn-tunnel-toggle');
  const btnWsTrust = byId('btn-ws-trust');
  const btnWsFullAuto = buttonById('btn-ws-full-auto');
  const btnWsReadonly = byId('btn-ws-readonly');
  const diagOutput = byId('diag-output');
  const btnCopyClash = buttonById('btn-copy-clash');
  const inputNgrokToken = inputById('input-ngrok-token');
  const inputNgrokDomain = inputById('input-ngrok-domain');
  const selProxyMode = selectById('sel-proxy-mode');
  const chkCfNamed = inputById('chk-cf-named');
  const chkCfHttp2 = inputById('chk-cf-http2');
  const inputCfToken = inputById('input-cf-token');
  const inputCfPublicUrl = inputById('input-cf-public-url');
  const inputCustomUrl = inputById('input-custom-url');
  const inputCustomCfg = inputById('input-custom-cfg');

  let lastClashRules = '';
  let reconnectTimer: number | null = null;
  let reconnectNextAtMs: number | null = null;
  let reconnectKey = '';
  let bannerKey = '';
  let copyOpSeq = 0;
  let cfUrlDirty = false;
  let customUrlDirty = false;
  let customCfgDirty = false;
  let lastSyncedProxyMode: ProxyMode | null = null;

  const stopReconnectTimer = () => {
    if (reconnectTimer !== null) {
      window.clearInterval(reconnectTimer);
      reconnectTimer = null;
    }
  };

  const activeMcpUrl = () => {
    const snap = appStore.get();
    return snap?.mcp_endpoint_url || snap?.mcp_local_url || '';
  };

  const announceCopyStatus = (msg: string) => {
    const live = byId('sr-live-polite');
    if (live) live.textContent = msg;
    toast(msg);
  };

  const copyTextWithToast = (text: string, okMsg: string, warnLocal = true, btn?: HTMLElement | null) => {
    if (!text) return announceCopyStatus('连接地址尚未就绪');
    const seq = ++copyOpSeq;
    const suffix = warnLocal && isLocalFallbackState(appStore.get()) ? '（本机地址，点「开始连接」才有公网）' : '';
    void writeClipboardText(text)
      .then((ok) => {
        if (seq !== copyOpSeq) return;
        if (ok) {
          if (btn) flashCopySuccess(btn);
          announceCopyStatus(`${okMsg}${suffix}`);
        } else {
          btn?.classList.remove('is-copy-ok');
          announceCopyStatus('复制失败，请检查系统剪贴板权限');
        }
      })
      .catch(() => {
        if (seq !== copyOpSeq) return;
        btn?.classList.remove('is-copy-ok');
        announceCopyStatus('复制失败，请检查系统剪贴板权限');
      });
  };

  const renderCloudConnBanner = () => {
    const banner = byId('cloud-conn-banner');
    if (!banner) return;
    const snap = appStore.get();
    const tunnelAlive =
      !snap?.kill_switched &&
      (snap?.tunnel_state.phase !== 'Off' || snap?.config.tunnel_kind === 'none');
    const sameWs = !s.wsId || !snap?.active_workspace_id || s.wsId === snap.active_workspace_id;
    if (s.wsName && tunnelAlive && sameWs) {
      banner.replaceChildren(
        mk('span', 'cloud-conn-txt', formatCloudConnectedBanner(s.wsName)),
        mk('span', 'cloud-conn-cta', '查看/撤回 ›'),
      );
      banner.hidden = false;
    } else {
      banner.hidden = true;
      banner.replaceChildren();
    }
  };

  const syncBridgeBarVisibility = () => {
    const bar = byId('bridge-bar');
    const btn = buttonById('btn-bridge-toggle');
    if (bar) bar.hidden = false;
    if (btn) {
      setAttr(btn, 'aria-expanded', 'true');
      btn.classList.add('is-open');
    }
  };

  const renderTunnelStatus = (st: TunnelState, kill: boolean, snap: AppStateSnapshot | null) => {
    stopReconnectTimer();
    const ph = st.phase;
    const busy = ph === 'Online' || ph === 'Starting' || ph === 'Probing' || ph === 'DegradedReconnecting';
    const netCls = ph === 'Online' ? (st.latency_ms >= 1200 ? ' net-slow' : st.latency_ms >= 350 ? ' net-mid' : '') : '';

    const dot = byId('live-dot');
    if (dot) {
      dot.className = kill || ph === 'Error' ? 'live-dot error' : ph === 'Online' ? `live-dot on${netCls}` : busy ? 'live-dot starting' : 'live-dot';
    }

    const cfgK = snap?.config.tunnel_kind ?? 'cloudflare';
    const runK = busy && snap?.active_tunnel_kind ? snap.active_tunnel_kind : cfgK;
    const lbl = CH_META.find((m) => m[0] === runK)?.[1] ?? '固定域名';

    const rec = ph === 'DegradedReconnecting' && !kill;
    const retryKey = rec ? `${runK}/${st.attempt}` : '';
    if (reconnectKey !== retryKey) {
      reconnectKey = retryKey;
      reconnectNextAtMs = rec ? Date.now() + tunnelRetryDelaySeconds(st.attempt) * 1000 : null;
    }
    const remainingSeconds = () =>
      reconnectNextAtMs === null ? null : Math.max(0, Math.ceil((reconnectNextAtMs - Date.now()) / 1000));
    const err = byId('err-banner');
    const isError = ph === 'Error' && !kill;
    const issue = rec ? st.reason : isError ? st.message : '';
    const parts = extractErrorParts(issue);
    const retryText = (seconds: number | null) => (rec ? formatTunnelRetryStatus({ ...st, reason: parts.message }, seconds) : '');
    const nextBannerKey = rec || isError
      ? JSON.stringify([ph, runK, issue, isError ? st.suggestion : '', Boolean(snap?.has_ngrok_token)])
      : '';
    if (err && bannerKey !== nextBannerKey) {
      bannerKey = nextBannerKey;
      err.hidden = !nextBannerKey;
      err.className = rec ? 'err-banner warn' : 'err-banner';
      if (!nextBannerKey) {
        err.replaceChildren();
      } else {
        const message = isError
          ? `${parts.message}${st.suggestion ? `：${st.suggestion}` : ''}`
          : retryText(remainingSeconds());
        renderTechErrorBox(err, message, parts.detail);
        const actRow = mk('div', 'err-banner-actions');
        const addBtn = (text: string, primary: boolean, fn: () => void | Promise<unknown>) =>
          actRow.append(mkBusyBtn(text, primary, fn, actRow));
        const switchAndConnect = (nextKind: TunnelKind, labelText: string) => {
          if (s.rc?.force_blocked) return toast('当前版本过旧，已暂停开启新的云电脑连接');
          toast(`正在切换至${labelText}并连接…`);
          return ipc.startTunnel(nextKind).then(async (nextSt) => {
            await coreCtrl.refresh();
            if (nextSt.phase === 'Online') copyTextWithToast(activeMcpUrl(), `已连上${labelText}并复制地址`, false);
          }).catch(failMsg('连接失败'));
        };
        if (runK === 'tailscale') {
          addBtn('打开并连接 Tailscale', true, () =>
            ipc.hubHelperAction('tailscale_launch_gui').then((r) => toast(r.message)).catch(failMsg('启动 Tailscale 失败')),
          );
          addBtn('改用免注册线路并连接', false, () => switchAndConnect('cloudflare', '免注册线路'));
        } else if (runK === 'cloudflare') {
          if (snap?.has_ngrok_token) addBtn('改用固定域名连接', true, () => switchAndConnect('ngrok', '固定域名'));
          addBtn('改用 Tailscale 连接', !snap?.has_ngrok_token, () => switchAndConnect('tailscale', 'Tailscale'));
          addBtn('网络自诊', false, () => settingsCtrl.openSetGroup('bridge'));
        } else if (runK === 'ngrok') {
          addBtn('改用免注册线路并连接', true, () => switchAndConnect('cloudflare', '免注册线路'));
          addBtn('网络自诊', false, () => settingsCtrl.openSetGroup('bridge'));
        } else {
          addBtn('改用免注册线路并连接', true, () => switchAndConnect('cloudflare', '免注册线路'));
        }
        addBtn('打开连接向导', false, () => routerCtrl.openHub('home'));
        if (actRow.childElementCount > 0) err.append(actRow);
      }
    }

    const retryCaption = rec ? err?.firstElementChild : null;
    const updateStatusText = () => {
      const countdown = remainingSeconds();
      const statusText = kill
        ? '● 已断开 (仅只读)'
        : ph === 'Online'
          ? `● ${lbl} · ${st.latency_ms}ms`
          : ph === 'Starting'
            ? `● ${lbl} 连接中…`
            : ph === 'Probing'
              ? `● ${lbl} 测速中…`
              : ph === 'DegradedReconnecting'
                ? `● 重连 #${st.attempt}${countdown ? ` (${countdown}s)` : ''}`
                : ph === 'Error'
                  ? `● ${lbl} 出错`
                  : `${lbl} · 未连接`;

      if (statusPillBtn) {
        statusPillBtn.className = kill ? 'ctrl-status killed' : ph === 'Online' ? `ctrl-status online${netCls}` : 'ctrl-status';
        const caption = `${statusText} ▾`;
        if (statusPillBtn.textContent !== caption) statusPillBtn.textContent = caption;
      }
      setTxt('mini-status-chip', statusText.replace(/^●\s*/, ''));

      if (retryCaption) {
        const text = retryText(countdown);
        if (retryCaption.textContent !== text) retryCaption.textContent = text;
      }
      if (!countdown && reconnectTimer !== null) {
        window.clearInterval(reconnectTimer);
        reconnectTimer = null;
      }
    };
    updateStatusText();
    if (rec && remainingSeconds() && !document.hidden) {
      reconnectTimer = window.setInterval(updateStatusText, 1000);
    }

    const wsLabel = basenameOfPath(snap?.config.active_workspace);
    const chipText = kill
      ? '已断开'
      : ph === 'Online'
        ? '已连接'
        : ph === 'Starting' || ph === 'Probing'
          ? '连接中'
          : ph === 'DegradedReconnecting'
            ? `重连#${st.attempt}`
            : ph === 'Error'
              ? '连接出错'
              : '未连接';
    setTxt('bridge-chip-label', chipText);
    const chipBtn = buttonById('btn-bridge-toggle');
    if (chipBtn) chipBtn.title = `${lbl} · ${wsLabel} · 云电脑连接状态`;

    if (btnTunnelToggle) {
      const blocked = Boolean(s.rc?.force_blocked) && !busy;
      btnTunnelToggle.textContent = busy ? '停止' : blocked ? '需更新' : '开始连接';
      btnTunnelToggle.dataset.busy = busy ? '1' : '0';
      if (busy) btnTunnelToggle.disabled = false;
      btnTunnelToggle.title = blocked ? '当前版本过旧，已暂停开启新的云电脑连接，请先在顶部下载新版' : '';
    }
    const bk = buttonById('btn-kill-switch');
    if (bk) {
      bk.classList.toggle('active', kill);
      bk.dataset.holdBypass = kill ? '1' : '0';
      bk.textContent = kill ? '已断开 · 点此恢复' : '断开';
      bk.title = kill ? '已断开 · 点此恢复云电脑连接 (Ctrl+Shift+Alt+X)' : '长按立刻断开云端连接 (Ctrl+Shift+Alt+X)';
    }

    const pendingCount = snap?.pending_approvals_count ?? 0;
    const pendingBtn = buttonById('pending-approvals-badge');
    if (pendingBtn) {
      pendingBtn.hidden = pendingCount <= 0;
      pendingBtn.textContent = `待确认 ${pendingCount}`;
    }
    routerCtrl.renderToolboxes();
  };

  const updateTunnelSubBoxes = (kind: TunnelKind) => {
    for (const k of ['ngrok', 'cloudflare', 'custom']) setHid(`box-${k}`, kind !== k);
  };

  const completeSwitchWithConfirm = async (
    res: Parameters<typeof completeWorkspaceSwitch>[0],
    fallbackPath: string | null,
  ): Promise<boolean> => {
    if (!res) return false;
    if (res.switched) return true;
    if (!res.requires_job_confirm) return false;
    const ok = await askConfirm(
      `当前文件夹仍有 ${res.active_job_count} 个后台任务在运行，切换将终止这些任务，确定继续？`,
      '确认切换',
    );
    if (!ok) return false;
    return Boolean(await completeWorkspaceSwitch(res, fallbackPath, ipc.switchWorkspace, () => true));
  };

  const renderExtraWorkspaces = bindExtraWorkspaces(
    buttonById('btn-add-ws'),
    byId('ws-extra-bar'),
    () => coreCtrl.refresh(),
    toast,
    failMsg,
  );

  const renderBridgeWorkspace = (snap: AppStateSnapshot) => {
    const cfg = snap.config;
    renderTunnelStatus(snap.tunnel_state, snap.kill_switched, snap);

    setTxt('ws-name', basenameOfPath(cfg.active_workspace));
    const wsPathEl = byId('ws-path');
    if (wsPathEl) {
      wsPathEl.textContent = formatCompactPath(cfg.active_workspace, 32);
      wsPathEl.title = cfg.active_workspace ?? '';
    }
    const bridgeBarEl = byId('bridge-bar');
    if (bridgeBarEl) {
      bridgeBarEl.classList.toggle('is-no-workspace', !cfg.active_workspace);
      bridgeBarEl.classList.toggle('is-disconnected', snap.tunnel_state.phase !== 'Online' && cfg.tunnel_kind !== 'none');
    }
    const pickWsBtn = buttonById('btn-pick-ws');
    if (pickWsBtn) pickWsBtn.classList.toggle('ctrl-accent', !cfg.active_workspace);
    const openWsBtn = buttonById('btn-open-ws');
    if (openWsBtn) openWsBtn.disabled = !cfg.active_workspace;

    const setPill = (el: HTMLElement | null, on: boolean, onLabel: string, offLabel: string, cls: string) => {
      if (!el) return;
      el.textContent = on ? onLabel : offLabel;
      setAttr(el, 'aria-pressed', String(on));
      el.classList.toggle(cls, on);
    };
    setPill(btnWsTrust, Boolean(snap.workspace_trusted), '自动批准写入', '写入前确认', 'is-tr');
    const isReadonly = Boolean(snap.active_workspace_readonly);
    const isFullAuto = Boolean(snap.workspace_full_auto) && !isReadonly;
    if (btnWsFullAuto) {
      setAttr(btnWsFullAuto, 'aria-pressed', String(isFullAuto));
      btnWsFullAuto.classList.toggle('is-fa', isFullAuto);
      btnWsFullAuto.disabled = isReadonly;
      const faTitle = byId('fa-pill-title');
      const faDesc = byId('fa-pill-desc');
      if (faTitle) faTitle.textContent = isFullAuto ? '全自动模式 · 已开启' : '全自动模式';
      if (faDesc) {
        faDesc.textContent = isReadonly
          ? '只读模式下不可开启'
          : isFullAuto
            ? '常规改写与命令自动放行 · 仅拦红线'
            : '关闭中 · 常规命令与改动会先确认';
      }
      btnWsFullAuto.title = isReadonly
        ? '只读模式下不可开启全自动模式'
        : isFullAuto
          ? '已开启全自动模式（点击切回先确认）'
          : '点击开启全自动模式（高危红线仍会弹窗）';
    }
    setPill(btnWsReadonly, isReadonly, '仅只读', '允许写入', 'is-ro');

    const extras = cfg.extra_workspaces ?? [];
    renderExtraWorkspaces(extras);
    if (wsSelectMenu) {
      wsSelectMenu.replaceChildren();
      for (const bm of cfg.recent_workspaces) {
        const isCur = bm.path === cfg.active_workspace;
        const btn = mkBtn(`ws-menu-item${isCur ? ' active' : ''}`);
        const top = mk('div', 'ws-menu-top');
        top.append(
          mk('span', 'ws-menu-name', `${basenameOfPath(bm.path)}${bm.read_only ? ' · 仅只读' : ''}`),
          mk('small', undefined, isCur ? '当前' : extras.includes(bm.path) ? '同时授权中' : ''),
        );
        btn.append(top, mk('span', 'ws-menu-path', bm.path));
        evOn(btn, 'click', () => {
          settingsCtrl.closeMenus();
          if (isCur) return;
          void ipc.switchWorkspace(bm.path, false).then(async (res) => {
            if (await completeSwitchWithConfirm(res, bm.path)) {
              toast('已切换给 AI 的文件夹');
              await coreCtrl.refresh();
            }
          }).catch(failMsg('切换失败'));
        });
        wsSelectMenu.append(btn);
      }
      const addBtn = mkBtn('ws-menu-add', '+ 选择其他文件夹…');
      evOn(addBtn, 'click', () => { settingsCtrl.closeMenus(); byId('btn-pick-ws')?.click(); });
      wsSelectMenu.append(addBtn);
    }

    const wsExcBar = byId('ws-exceptions-bar');
    if (wsExcBar) {
      wsExcBar.replaceChildren();
      const prefixes = cfg.workspace_policies?.[snap.active_workspace_id]?.allowed_command_prefixes ?? [];
      const showTrustExc = Boolean(snap.workspace_trusted) && !snap.workspace_full_auto;
      wsExcBar.hidden = !showTrustExc && prefixes.length === 0;
      if (snap.workspace_trusted && !snap.workspace_full_auto) {
        const chip = mk('span', 'ws-exc-chip ws-exc-trust');
        const revBtn = mkBtn('ws-exc-revoke', '收回');
        evOn(revBtn, 'click', () => {
          void ipc.setWorkspaceTrust(false).then(() => {
            toast('已收回「始终允许此文件夹」');
            return coreCtrl.refresh();
          }).catch(fail);
        });
        chip.append(mk('span', undefined, '例外：始终允许此文件夹'), revBtn);
        wsExcBar.append(chip);
      }
      for (const prefix of prefixes) {
        const chip = mk('span', 'ws-exc-chip ws-exc-cmd');
        const lbl = mk('span', undefined, `放行命令：${prefix}`);
        lbl.title = prefix;
        const revBtn = mkBtn('ws-exc-revoke', '收回');
        evOn(revBtn, 'click', () => {
          void ipc.revokeCommandPrefix(snap.active_workspace_id, prefix).then((ok) => {
            toast(ok ? `已收回「${prefix}」自动放行` : '未找到该放行规则');
            return coreCtrl.refresh();
          }).catch(fail);
        });
        chip.append(lbl, revBtn);
        wsExcBar.append(chip);
      }
    }

    let legacyImported = false;
    try { legacyImported = localStorage.getItem('axon.v2.legacyImported') === '1'; } catch {}
    setHid('legacy-banner', snap.has_ngrok_token || snap.has_cf_token || legacyImported);
    document.querySelectorAll<HTMLInputElement>('input[name="tunnel"]').forEach((r) => { r.checked = r.value === cfg.tunnel_kind; });
    document.querySelectorAll<HTMLButtonElement>('.ch-menu-item').forEach((b) => { b.classList.toggle('active', b.dataset.ch === cfg.tunnel_kind); });
    updateTunnelSubBoxes(cfg.tunnel_kind);

    if (inputNgrokToken) inputNgrokToken.placeholder = snap.has_ngrok_token ? '已保存（更换才填）' : '粘贴固定线路连接密码';
    if (inputNgrokDomain && !s.dDirty) inputNgrokDomain.value = cfg.ngrok_domain ?? '';
    lastSyncedProxyMode = cfg.proxy_mode;
    syncProxyModeSelect(selProxyMode, cfg.proxy_mode);
    setChk(chkCfNamed, cfg.cf_named_tunnel);
    setChk(chkCfHttp2, cfg.cloudflare_protocol === 'http2');
    setHid('cf-token-row', !cfg.cf_named_tunnel);
    if (inputCfToken) inputCfToken.placeholder = snap.has_cf_token ? '已保存' : '备用线路连接密码';
    if (inputCfPublicUrl && !cfUrlDirty) inputCfPublicUrl.value = cfg.custom_tunnel_url ?? '';
    if (inputCustomUrl && !customUrlDirty) inputCustomUrl.value = cfg.custom_tunnel_url ?? '';
    if (inputCustomCfg && !customCfgDirty) inputCustomCfg.value = cfg.custom_tunnel_config ?? '';
  };

  const applyRemoteConfigState = (rc: RemoteConfigState) => {
    s.rc = rc;
    const blockBanner = byId('version-block-banner');
    const blockText = byId('version-block-text');
    const blockDlBtn = buttonById('btn-ver-block-dl');
    if (blockBanner) blockBanner.hidden = !rc.force_blocked;
    if (blockText) blockText.textContent = formatVersionBlockText(rc.min_version);
    if (blockDlBtn) blockDlBtn.hidden = !isSafeHttpUrl(rc.download_url);

    const updBanner = byId('version-update-banner');
    const updText = byId('version-update-text');
    const updDlBtn = buttonById('btn-ver-upd-dl');
    const showUpd = shouldShowUpdateBanner(rc, getDismissedVer());
    if (updBanner) updBanner.hidden = !showUpd;
    if (updText && rc.latest_version) updText.textContent = formatVersionUpdateText(rc.latest_version, rc.release_notes);
    if (updDlBtn) updDlBtn.hidden = !isSafeHttpUrl(rc.download_url);

    const curSnap = appStore.get();
    if (curSnap) renderTunnelStatus(curSnap.tunnel_state, curSnap.kill_switched, curSnap);
    routerCtrl.onHubRc();
  };

  const openRemoteDownload = () => {
    const url = s.rc?.download_url;
    if (!isSafeHttpUrl(url)) return toast('暂未配置安全的下载地址，请联系提供方获取新版');
    void ipc.openExternalUrl(url).catch(fail);
  };
  onClick('btn-ver-block-dl', openRemoteDownload);
  onClick('btn-ver-upd-dl', openRemoteDownload);
  onClick('btn-ver-upd-dismiss', () => {
    const ver = s.rc?.latest_version?.trim();
    if (ver) setDismissedVer(ver);
    setHid('version-update-banner', true);
  });

  onClick('btn-copy-mcp', () => copyTextWithToast(activeMcpUrl(), '已复制完整连接地址', true, byId('btn-copy-mcp')));

  document.querySelectorAll<HTMLButtonElement>('.copy-preset-btn').forEach((btn) => {
    evOn(btn, 'click', () => {
      const mode = btn.dataset.copyMode;
      settingsCtrl.closeMenus();
      if (!isCopyMode(mode)) return;
      const url = activeMcpUrl();
      if (!url) return toast('请先点击「开始连接」');
      const payload = buildUniversalCopyPayload(mode, url);
      if (!payload.text) return toast('当前地址里没有连接密码');
      copyTextWithToast(payload.text, `已复制${payload.label}`, mode !== 'token');
    });
  });

  onClick('btn-quick-oauth', () => {
    settingsCtrl.closeMenus();
    void ipc.startOAuthPairing(300).then((r) => {
      setTxt('oauth-pin-badge', `配对码: ${r.pin} (${r.expires_in_secs}s)`);
      setHid('oauth-pin-badge', false);
      const ep = splitMcpEndpointAndToken(activeMcpUrl()).endpoint;
      if (ep) void writeClipboardText(ep).catch(() => {});
      toast(`5 分钟配对码 ${r.pin}（已复制连接地址）`);
    }).catch(failMsg('开启配对失败'));
  });

  onClick('btn-tunnel-toggle', () => {
    if (!btnTunnelToggle) return;
    const isBusy = btnTunnelToggle.dataset.busy === '1';
    if (!isBusy && s.rc?.force_blocked) return toast('当前版本过旧，已暂停开启新的云电脑连接，请先在顶部下载新版');
    if (isBusy) {
      btnTunnelToggle.disabled = true;
      void ipc.stopTunnel().then(() => coreCtrl.refresh()).then(() => toast('已断开连接')).catch(fail).finally(() => { btnTunnelToggle.disabled = false; });
      return;
    }
    btnTunnelToggle.disabled = true;
    const checkedTunnel = document.querySelector<HTMLInputElement>('input[name="tunnel"]:checked')?.value;
    const kind = isTunnelKind(checkedTunnel) ? checkedTunnel : appStore.get()?.config.tunnel_kind ?? 'cloudflare';
    const unlockTimer = window.setTimeout(() => { if (btnTunnelToggle) btnTunnelToggle.disabled = false; }, 350);
    void ipc.startTunnel(kind).then(async (ts) => {
      await coreCtrl.refresh();
      if (ts.phase === 'Online') copyTextWithToast(activeMcpUrl(), '已连上并复制连接地址', false);
    }).catch(failMsg('连接失败')).finally(() => {
      window.clearTimeout(unlockTimer);
      btnTunnelToggle.disabled = false;
    });
  });

  const killBtn = buttonById('btn-kill-switch');
  if (killBtn) {
    ctx.unlisteners.push(
      attachHoldToConfirm(killBtn, {
        durationMs: 700,
        holdLabel: '长按以断开',
        onConfirm: () => {
          killBtn.disabled = true;
          const killed = Boolean(appStore.get()?.kill_switched);
          return (killed ? ipc.releaseKillSwitch() : ipc.triggerKillSwitch())
            .then(() => coreCtrl.refresh())
            .then(() => toast(killed ? '已恢复云电脑连接' : '已断开，AI 暂时无法操作电脑'))
            .catch(fail)
            .finally(() => { killBtn.disabled = false; });
        },
      }),
    );
  }

  onClick('btn-pick-ws', () => {
    void ipc.pickWorkspaceFolder().then(async (r) => {
      if (await completeSwitchWithConfirm(r, null)) {
        s.mSeq += 1;
        s.sSeq += 1;
        s.lSeq += 1;
        toast('已切换给 AI 的文件夹');
        await coreCtrl.refresh();
      }
    }).catch(failMsg('选择文件夹失败'));
  });
  onClick('btn-open-ws', () => void ipc.openPathInExplorer('workspace').catch(fail));
  onClick('btn-ws-trust', () => {
    void ipc.setWorkspaceTrust(!(appStore.get()?.workspace_trusted ?? false)).then((ok) => {
      toast(ok ? '已切为「自动批准写入」（高危红线仍弹窗）' : '已切为「写入前确认」');
      return coreCtrl.refresh();
    }).catch(fail);
  });
  let faStretchTm: number | null = null;
  evOn(btnWsFullAuto, 'click', () => {
    const snap = appStore.get();
    if (snap?.active_workspace_readonly) return toast('只读模式下不可开启全自动模式');
    if (btnWsFullAuto && !window.matchMedia?.('(prefers-reduced-motion:reduce)').matches) {
      btnWsFullAuto.classList.add('is-stretch');
      if (faStretchTm !== null) window.clearTimeout(faStretchTm);
      faStretchTm = window.setTimeout(() => {
        btnWsFullAuto.classList.remove('is-stretch');
        faStretchTm = null;
      }, 170);
    }
    const next = !(snap?.workspace_full_auto ?? false);
    void ipc.setWorkspaceFullAuto(next).then((ok) => {
      toast(ok ? '已开启「全自动模式」（高危红线仍弹窗）' : '已切回「先确认」');
      return coreCtrl.refresh();
    }).catch(fail);
  });
  onClick('btn-ws-readonly', () => {
    const nextRo = !(appStore.get()?.active_workspace_readonly ?? false);
    void ipc.toggleWorkspaceReadonly(nextRo).then(() => {
      toast(nextRo ? '已设为「仅只读」' : '已设为「允许写入」');
      return coreCtrl.refresh();
    }).catch(fail);
  });

  const saveLegacySettings = (p: Parameters<typeof ipc.saveSettings>[0], msg?: string) => {
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.saveSettings(p), msg);
  };

  const needsCreds = (k: TunnelKind): boolean => {
    const snap = appStore.get();
    if (!snap) return false;
    if (k === 'ngrok') return !snap.has_ngrok_token;
    if (k === 'cloudflare') {
      return snap.config.cf_named_tunnel && (!snap.has_cf_token || !snap.config.custom_tunnel_url);
    }
    return k === 'custom' && !snap.config.custom_tunnel_url;
  };

  const selectTunnelKind = (kind: TunnelKind, autoReconnect = true) => {
    settingsCtrl.closeMenus();
    updateTunnelSubBoxes(kind);
    const lbl = CH_META.find((m) => m[0] === kind)?.[1] ?? kind;
    if (needsCreds(kind)) {
      void ipc.saveSettings({ tunnel_kind: kind }).then((snap) => {
        coreCtrl.commit(snap);
        settingsCtrl.openSetGroup('bridge');
        toast(`请先填写 ${lbl} 凭证`);
      }).catch(fail);
      return;
    }
    if (autoReconnect && btnTunnelToggle?.dataset.busy === '1' && appStore.get()?.active_tunnel_kind !== kind) {
      if (s.rc?.force_blocked) return toast('当前版本过旧，已暂停开启新的云电脑连接，请先在顶部下载新版');
      btnTunnelToggle.disabled = true;
      toast(`正在热切至 ${lbl}…`);
      void ipc.startTunnel(kind).then(async (ts) => {
        await coreCtrl.refresh();
        if (ts.phase === 'Online') copyTextWithToast(activeMcpUrl(), `已切至 ${lbl} 并复制地址`, false);
      }).catch(failMsg('切换失败')).finally(() => { btnTunnelToggle.disabled = false; });
      return;
    }
    saveLegacySettings({ tunnel_kind: kind }, `已选 ${lbl}，点「开始连接」即连`);
  };

  document.querySelectorAll<HTMLInputElement>('input[name="tunnel"]').forEach((r) => {
    evOn(r, 'change', () => {
      if (r.checked && isTunnelKind(r.value)) selectTunnelKind(r.value, false);
    });
  });

  if (chQuickMenu) {
    for (const [k, label, desc] of CH_META) {
      const m = mkBtn('ch-menu-item');
      m.dataset.ch = k;
      m.append(mk('span', undefined, label), mk('small', undefined, desc));
      evOn(m, 'click', () => selectTunnelKind(k, true));
      chQuickMenu.append(m);
    }
  }

  for (const [el, fn] of [
    [inputNgrokDomain, () => { s.dDirty = true; }],
    [inputCfPublicUrl, () => { cfUrlDirty = true; }],
    [inputCustomUrl, () => { customUrlDirty = true; }],
    [inputCustomCfg, () => { customCfgDirty = true; }],
  ] as const) evOn(el, 'input', fn);

  onClick('btn-save-ngrok', () => {
    const proxyMode = resolveProxyModeForSave(selProxyMode?.value, appStore.get()?.config.proxy_mode ?? lastSyncedProxyMode);
    const payload: SaveSettingsPayload = {
      tunnel_kind: 'ngrok',
      ngrok_authtoken: inputNgrokToken?.value.trim() || null,
      ngrok_domain: inputNgrokDomain?.value.trim() ?? '',
    };
    if (proxyMode !== undefined) payload.proxy_mode = proxyMode;
    saveLegacySettings(payload, '固定域名线路已保存');
    if (inputNgrokToken) inputNgrokToken.value = '';
    s.dDirty = false;
  });

  if (chkCfNamed) evOn(chkCfNamed, 'change', () => {
    setHid('cf-token-row', !chkCfNamed.checked);
    saveLegacySettings({ cf_named_tunnel: chkCfNamed.checked });
  });
  if (chkCfHttp2) evOn(chkCfHttp2, 'change', () => {
    saveLegacySettings({ cloudflare_protocol: chkCfHttp2.checked ? 'http2' : 'auto' });
  });
  onClick('btn-save-cf', () => {
    const cfHost = inputCfPublicUrl?.value.trim() || '';
    const normCfUrl = cfHost ? (cfHost.startsWith('http://') || cfHost.startsWith('https://') ? cfHost : `https://${cfHost}`) : null;
    saveLegacySettings(
      {
        tunnel_kind: 'cloudflare',
        cf_named_tunnel: chkCfNamed?.checked ?? true,
        cloudflare_protocol: chkCfHttp2?.checked ? 'http2' : 'auto',
        cloudflare_token: inputCfToken?.value.trim() || null,
        custom_tunnel_url: normCfUrl,
      },
      '免注册线路已保存',
    );
    if (inputCfToken) inputCfToken.value = '';
    cfUrlDirty = false;
  });
  onClick('btn-save-custom', () => {
    saveLegacySettings(
      {
        tunnel_kind: 'custom',
        custom_tunnel_url: inputCustomUrl?.value.trim() ?? '',
        custom_tunnel_config: inputCustomCfg?.value.trim() ?? '',
      },
      '自建中转已保存',
    );
    customUrlDirty = false;
    customCfgDirty = false;
  });

  onClick('btn-import-legacy', () => {
    void ipc.applyLegacyImport().then((o) => {
      s.dDirty = false;
      try { localStorage.setItem('axon.v2.legacyImported', '1'); } catch {}
      coreCtrl.commit(o.snapshot);
      const p = [o.workspace_applied && '文件夹', o.tunnel_applied && '连接线路', o.secrets_imported && '连接密码'].filter(Boolean);
      const msg = p.length ? `已导入：${p.join('、')}` : '未发现需覆盖项';
      setTxt('legacy-preview', msg);
      toast(msg);
    }).catch(failMsg('导入失败'));
  });

  onClick('btn-run-diag', () => {
    const wrap = byId('diag-output-wrap');
    if (wrap) wrap.hidden = false;
    if (diagOutput) diagOutput.textContent = '正在检查本机代理与网络连通性…';
    void ipc.runNetDiag().then((r) => {
      lastClashRules = r.suggested_clash_rules;
      if (wrap && diagOutput) {
        wrap.hidden = false;
        const summary = r.tcp_443_direct_ms != null || r.tcp_443_proxy_ms != null
          ? (r.clash_fake_ip_detected ? '网络通畅（检测到代理虚拟网卡模式，如连接不稳定建议开启直连规则）' : '网络连接正常')
          : '网络连通异常，请检查本机网络或代理设置后重试';
        const detailText = [
          `系统代理：${r.system_proxy ?? '无'}`,
          `代理虚拟网卡模式：${r.clash_fake_ip_detected ? '已命中' : '未命中'}`,
          `直连延迟：${r.tcp_443_direct_ms ?? '-'}ms ｜ 代理延迟：${r.tcp_443_proxy_ms ?? '-'}ms`,
          lastClashRules,
        ].filter(Boolean).join('\n');
        diagOutput.replaceChildren();
        renderTechErrorBox(diagOutput, summary, detailText);
      }
      if (btnCopyClash) btnCopyClash.hidden = !lastClashRules;
    }).catch(fail);
  });
  onClick('btn-copy-clash', () => {
    if (lastClashRules) copyTextWithToast(lastClashRules, '已复制代理直连规则', false, byId('btn-copy-clash'));
  });

  onClick('btn-move-to-desktop', () => {
    void ipc.copyPortableToDesktop().then((dest) => {
      setHid('temp-dir-banner', true);
      toast(`已复制到桌面文件夹：${dest}，下次从桌面启动即可保住配置`);
    }).catch(failMsg('复制到桌面失败'));
  });
  onClick('btn-401-copy-latest', () => {
    setHid('mcp-401-banner', true);
    copyTextWithToast(activeMcpUrl(), '已复制最新连接地址，去云电脑粘贴替换即可', false);
  });
  onClick('btn-401-dismiss', () => setHid('mcp-401-banner', true));

  registerBridgeCtrl({
    renderConn: renderCloudConnBanner,
    renderTun: renderTunnelStatus,
    stopRec: stopReconnectTimer,
    syncBridge: syncBridgeBarVisibility,
    renderWs: renderBridgeWorkspace,
    copyWithToast: copyTextWithToast,
    applyRc: applyRemoteConfigState,
    saveCfg: saveLegacySettings,
  });
}

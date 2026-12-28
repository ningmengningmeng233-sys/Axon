import { renderSettingsSections } from './settings_schema.ts';
import { openWhatsNewCard, syncUpdatePolicyUi, triggerManualUpdateCheck } from './updater_ctrl.ts';
import { getLocale, normalizeLocale, setLocale, syncConfigLocale } from '../shared/i18n/index.ts';
import { renderIcon, renderIconHtml, type IconName } from '../shared/icons.ts';
import {
  askConfirm,
  DEFAULT_MONITOR_CONFIG,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type AppStateSnapshot,
  type BallMenuShortcut,
  type MonitorConfig,
  type OnboardingProfile,
  type UsagePeriodKey,
  type WorkspaceRulesPayload,
} from '../shared/ipc.ts';
import { attachSlidingIndicator, bindGroupKeyNav } from '../shared/ui_moments.ts';
import { basenameOfPath, byId, domEl as mk, evOn, setAttr } from '../shared/format.ts';
import {
  computeSettingsSearchVisibility,
  createWorkspaceRulesLoader,
  parseIgnorePatternSet,
  toggleIgnorePresetText,
  type SettingsSearchItem,
} from './logic.ts';
import {
  appStore,
  bridgeCtrl,
  buttonById,
  coreCtrl,
  fail,
  failMsg,
  homeCtrl,
  inputById,
  isExportFormat,
  isUsagePeriodKey,
  mkBtn,
  onClick,
  quotaStore,
  registerSettingsCtrl,
  routerCtrl,
  selectById,
  setChk,
  setHid,
  setTxt,
  textareaById,
  toast,
  type PanelCtx,
} from './ctx.ts';

type MenuShortcutItem = BallMenuShortcut;
const MAX_MENU_SHORTCUTS = 6;
const DEFAULT_MENU_SHORTCUTS: MenuShortcutItem[] = [
  { id: 'dash', label: '用量统计', kind: 'builtin', target: 'open_dashboard' },
  { id: 'bridge', label: '开始/停止连接', kind: 'builtin', target: 'toggle_tunnel' },
  { id: 'orb_skin', label: '换球皮肤', kind: 'builtin', target: 'open_orb_skin' },
  { id: 'watchdog', label: '完工提醒', kind: 'builtin', target: 'toggle_watchdog' },
];
const CONTROL_CENTER_LIBRARY: ReadonlyArray<{ target: string; label: string; desc: string }> = [
  { target: 'toggle_tunnel', label: '开始/停止连接', desc: '一键开始或断开云电脑连接' },
  { target: 'open_hub_wizard', label: '连接向导', desc: '云电脑/手机/本机软件' },
  { target: 'open_qr_popup', label: '手机扫码', desc: '离线生成直连二维码' },
  { target: 'toggle_kill_switch', label: '一键断开', desc: '立刻断开云端连接' },
  { target: 'copy_bridge', label: '复制连接地址', desc: '一键复制给云电脑' },
  { target: 'open_dashboard', label: '用量统计', desc: '看趋势与明细' },
  { target: 'open_fingerprint_tab', label: '模型验真', desc: '检测模型接口真伪与速率' },
  { target: 'open_orb_skin', label: '换球皮肤', desc: '右键直选 7 款球与大小' },
  { target: 'toggle_watchdog', label: '完工提醒', desc: '一键静音或开启' },
  { target: 'toggle_panel', label: '打开主面板', desc: '呼出智枢主窗' },
  { target: 'open_workspace', label: '打开文件夹', desc: '打开给 AI 的文件夹' },
  { target: 'refresh_stats', label: '刷新用量', desc: '同步本地记录' },
];
const CC_ICON_MAP: Readonly<Record<string, IconName>> = {
  open_dashboard: 'apps',
  open_fingerprint_tab: 'shield',
  open_orb_skin: 'sparkle',
  toggle_tunnel: 'bolt',
  open_hub_wizard: 'tunnel',
  open_qr_popup: 'qr',
  toggle_kill_switch: 'stop',
  copy_bridge: 'link',
  toggle_watchdog: 'status',
  toggle_panel: 'terminal',
  open_workspace: 'folder',
  refresh_stats: 'refresh',
};

const ccIconSvg = (item: Pick<MenuShortcutItem, 'kind' | 'target'>): string =>
  renderIconHtml(
    item.kind === 'url' ? 'globe' : item.kind === 'path' ? 'folder' : (CC_ICON_MAP[item.target] ?? 'info'),
    { size: 14, className: 'cc-ico' },
  );

const hydrateSettingsHost = () => renderSettingsSections(byId('settings-sections-host'));
if (typeof document !== 'undefined') {
  if (document.readyState === 'loading') evOn(document, 'DOMContentLoaded', hydrateSettingsHost);
  else hydrateSettingsHost();
}

export function initSettingsCtrl(ctx: PanelCtx): void {
  hydrateSettingsHost();
  const { shell, s } = ctx;
  const chQuickMenu = byId('ch-quick-menu');
  const statusPillBtn = buttonById('status-latency-pill');
  const copyPresetMenu = byId('copy-preset-menu');
  const btnCopyMenu = buttonById('btn-copy-menu');
  const wsSelectMenu = byId('ws-select-menu');
  const wsSelectTrigger = buttonById('ws-select-trigger');
  const viewSwitcherMenu = byId('view-switcher-menu');
  const btnViewMenu = buttonById('btn-view-menu');
  const wsMoreMenu = byId('ws-more-menu');
  const btnWsMore = buttonById('btn-ws-more');
  const skinPickerPopover = byId('skin-picker-popover');
  const btnSkinPicker = buttonById('btn-skin-picker');
  const settingsDrawer = byId('settings-drawer');
  const rawLogBox = byId('raw-log-box');
  const diagOutput = byId('diag-output');
  const btnSaveRules = buttonById('btn-save-rules');
  const rulesIgnoreInput = textareaById('rules-ignore-input');
  const rulesMdInput = textareaById('rules-md-input');
  const inputToggleShortcut = inputById('input-toggle-shortcut');
  const optAutostart = inputById('opt-autostart');
  const optKeepAwake = inputById('opt-keep-awake');
  const selUpdatePolicy = selectById('sel-update-policy');
  const selOnboardingProfile = selectById('sel-onboarding-profile');
  const selUiLocale = selectById('sel-ui-locale');
  const selDefaultPeriod = selectById('sel-default-period');
  const selCurrency = selectById('sel-currency');
  const selRefreshInterval = selectById('sel-refresh-interval');
  const selRelayPercent = selectById('sel-relay-percent');
  const optCredScan = inputById('opt-cred-scan');
  const optEdgeDock = inputById('opt-edge-dock');
  const selEdgeDockSide = selectById('sel-edge-dock-side');
  const optShowBall = inputById('opt-show-ball');
  const optTaskWatchdog = inputById('opt-task-watchdog');
  const optTaskWatchdogSound = inputById('opt-task-watchdog-sound');
  const inputDailyBudget = inputById('input-daily-budget');
  const selBudgetCurrency = selectById('sel-budget-currency');
  const optEdgePeek = inputById('opt-edge-peek');
  const optHideFs = inputById('opt-hide-fs');
  const optStealth = inputById('opt-stealth');
  const optAutoConnect = inputById('opt-auto-connect');
  const optAutoReconnect = inputById('opt-auto-reconnect');
  const optAutoRo = inputById('opt-auto-ro');
  const optAutoWrite = inputById('opt-auto-write');
  const settingsSearchInput = inputById('settings-search-input');
  const btnClearSearch = buttonById('btn-clear-search');
  const selExportPeriod = selectById('sel-export-period');
  const menuEditorModal = byId('menu-editor-modal');
  const ccUrlDrawer = byId('cc-url-drawer');
  const btnCcToggleUrl = byId('btn-cc-toggle-url');

  let rulesDirty = false;
  let lastSettingsTriggerEl: HTMLElement | null = null;
  let lastMenuEditorTriggerEl: HTMLElement | null = null;
  let activeSettingsGroup = 'general';
  const narrowExpandedGroups = new Set<string>(['general']);
  let preSearchNarrowSnapshot: Set<string> | null = null;
  let lastSearchWasActive = false;
  let currentMenuShortcuts: MenuShortcutItem[] = [...DEFAULT_MENU_SHORTCUTS];

  const closeMenus = () => {
    for (const m of [chQuickMenu, copyPresetMenu, wsSelectMenu, wsMoreMenu, viewSwitcherMenu, skinPickerPopover]) {
      if (m) m.hidden = true;
    }
    for (const b of [statusPillBtn, btnCopyMenu, wsSelectTrigger, btnWsMore, btnViewMenu, btnSkinPicker]) {
      setAttr(b, 'aria-expanded', 'false');
    }
    btnViewMenu?.classList.remove('is-open');
  };

  const bindMenu = (btnId: string, menu: HTMLElement | null, btn?: HTMLElement | null, checkEmpty = false) => {
    onClick(btnId, (e) => {
      e.stopPropagation();
      if (!menu || (checkEmpty && menu.childElementCount === 0)) return;
      const wasOpen = !menu.hidden;
      closeMenus();
      menu.hidden = wasOpen;
      setAttr(btn, 'aria-expanded', String(!wasOpen));
    });
  };
  bindMenu('status-latency-pill', chQuickMenu, statusPillBtn);
  bindMenu('btn-copy-menu', copyPresetMenu, btnCopyMenu);
  bindMenu('ws-select-trigger', wsSelectMenu, wsSelectTrigger, true);
  bindMenu('btn-ws-more', wsMoreMenu, btnWsMore);

  const isDesktopSettingsSplit = () => (shell.clientWidth || (typeof window !== 'undefined' ? window.innerWidth : 0)) >= 760;

  const setGroupExpanded = (groupEl: Element, expanded: boolean) => {
    groupEl.classList.toggle('expanded', expanded);
    setAttr(groupEl.querySelector('.settings-section-toggle'), 'aria-expanded', String(expanded));
    groupEl.querySelector('.accordion-animated-container')?.classList.toggle('hidden', !expanded);
  };

  const syncSettingsSplitState = (groupId = activeSettingsGroup) => {
    activeSettingsGroup = groupId;
    document.querySelectorAll<HTMLButtonElement>('.settings-nav-item[data-settings-nav]').forEach((nav) => {
      const on = nav.dataset.settingsNav === groupId;
      nav.classList.toggle('active', on);
      setAttr(nav, 'aria-current', on ? 'page' : 'false');
    });
    if (settingsDrawer?.classList.contains('is-searching')) return;
    const wide = isDesktopSettingsSplit();
    document.querySelectorAll<HTMLElement>('.settings-collapsible-group').forEach((group) => {
      const gid = group.dataset.settingsGroup ?? '';
      const active = gid === groupId;
      group.classList.toggle('is-nav-active', active);
      group.hidden = false;
      setGroupExpanded(group, wide ? active : narrowExpandedGroups.has(gid));
    });
    if (settingsDrawer && !settingsDrawer.hidden) {
      if (groupId === 'general') routerCtrl.ensureEng(false);
      else if (groupId === 'monitor') homeCtrl.renderCreds();
    }
  };
  syncSettingsSplitState(activeSettingsGroup);

  const openSettingsDrawer = () => {
    if (!settingsDrawer) return;
    if (settingsDrawer.hidden && document.activeElement instanceof HTMLElement) {
      lastSettingsTriggerEl = document.activeElement;
    }
    settingsDrawer.hidden = false;
    syncSettingsSplitState(activeSettingsGroup);
    byId('btn-close-drawer')?.focus();
  };

  const closeSettingsDrawer = () => {
    if (!settingsDrawer || settingsDrawer.hidden) return;
    settingsDrawer.hidden = true;
    if (lastSettingsTriggerEl?.isConnected) {
      lastSettingsTriggerEl.focus();
      lastSettingsTriggerEl = null;
    }
  };

  const applySettingsSearch = (rawQuery: string) => {
    const drawerBody = byId('settings-drawer-body');
    const prevScrollTop = drawerBody?.scrollTop ?? 0;
    const keepSearchFocus = document.activeElement === settingsSearchInput;

    const items = Array.from(document.querySelectorAll<HTMLElement>('[data-search-item]'));
    const searchItems: SettingsSearchItem[] = items.map((el) => ({
      groupId: el.dataset.searchItem ?? '',
      keywords: `${el.dataset.searchKeywords ?? ''} ${el.textContent ?? ''}`,
    }));
    const res = computeSettingsSearchVisibility(rawQuery, searchItems);

    if (res.hasQuery && !lastSearchWasActive) {
      preSearchNarrowSnapshot = new Set(narrowExpandedGroups);
      lastSearchWasActive = true;
    }

    if (btnClearSearch) btnClearSearch.hidden = !res.hasQuery;
    settingsDrawer?.classList.toggle('is-searching', res.hasQuery);

    items.forEach((el, idx) => {
      const hit = res.itemMatches[idx];
      el.hidden = !hit;
      el.classList.toggle('is-search-hit', res.hasQuery && hit);
    });
    document.querySelectorAll<HTMLElement>('.settings-collapsible-group').forEach((group) => {
      const gid = group.dataset.settingsGroup ?? '';
      const matched = res.matchedGroups.has(gid);
      group.hidden = !matched;
      if (res.hasQuery && matched) setGroupExpanded(group, true);
    });
    if (!res.hasQuery) {
      if (lastSearchWasActive) {
        if (preSearchNarrowSnapshot) {
          narrowExpandedGroups.clear();
          for (const gid of preSearchNarrowSnapshot) narrowExpandedGroups.add(gid);
          preSearchNarrowSnapshot = null;
        }
        lastSearchWasActive = false;
      }
      syncSettingsSplitState(activeSettingsGroup);
    }
    setHid('settings-search-empty', res.matchedGroups.size > 0);
    if (drawerBody) drawerBody.scrollTop = prevScrollTop;
    if (keepSearchFocus && settingsSearchInput && document.activeElement !== settingsSearchInput) {
      settingsSearchInput.focus({ preventScroll: true });
    }
  };

  const openSettingsGroup = (groupId: string) => {
    closeMenus();
    closeMenuEditorModal();
    routerCtrl.closeHub();
    if (settingsSearchInput && settingsSearchInput.value) {
      settingsSearchInput.value = '';
      applySettingsSearch('');
    }
    narrowExpandedGroups.add(groupId);
    openSettingsDrawer();
    syncSettingsSplitState(groupId);
    const target = document.querySelector(`.settings-collapsible-group[data-settings-group="${groupId}"]`);
    if (target instanceof HTMLElement) target.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  };

  document.querySelectorAll<HTMLButtonElement>('.settings-nav-item[data-settings-nav]').forEach((nav) => {
    evOn(nav, 'click', () => {
      const gid = nav.dataset.settingsNav;
      if (!gid) return;
      if (settingsSearchInput && settingsSearchInput.value) {
        settingsSearchInput.value = '';
        applySettingsSearch('');
      }
      syncSettingsSplitState(gid);
      const body = byId('settings-drawer-body');
      if (body) body.scrollTop = 0;
    });
  });

  document.querySelectorAll('.settings-collapsible-group .settings-section-toggle').forEach((btn) => {
    evOn(btn, 'click', () => {
      const isSearching = Boolean(settingsDrawer?.classList.contains('is-searching'));
      if (isDesktopSettingsSplit() && !isSearching) return;
      const group = btn.closest('.settings-collapsible-group');
      if (!(group instanceof HTMLElement)) return;
      const expanded = !group.classList.contains('expanded');
      setGroupExpanded(group, expanded);
      if (!isSearching) {
        const gid = group.dataset.settingsGroup ?? '';
        if (gid) {
          if (expanded) {
            narrowExpandedGroups.add(gid);
            if (gid === 'general') routerCtrl.ensureEng(false);
            else if (gid === 'monitor') homeCtrl.renderCreds();
          } else {
            narrowExpandedGroups.delete(gid);
          }
        }
      }
    });
  });

  evOn(window, 'resize', () => syncSettingsSplitState(activeSettingsGroup));
  if (settingsSearchInput) evOn(settingsSearchInput, 'input', () => applySettingsSearch(settingsSearchInput.value));
  evOn(btnClearSearch, 'click', () => {
    if (settingsSearchInput) settingsSearchInput.value = '';
    applySettingsSearch('');
    settingsSearchInput?.focus({ preventScroll: true });
  });

  onClick('btn-settings-drawer', () => {
    closeMenus();
    closeMenuEditorModal();
    routerCtrl.closeHub();
    if (settingsDrawer?.hidden) openSettingsDrawer();
    else closeSettingsDrawer();
  });
  onClick('btn-close-drawer', () => closeSettingsDrawer());
  onClick('btn-min-panel', () => {
    closeMenus();
    if (isTauriRuntime()) void ipc.minimizeMainWindow().catch(() => {});
  });
  onClick('btn-close-panel', () => {
    closeMenus();
    if (isTauriRuntime()) void ipc.hideMainWindow().catch(() => {});
  });

  const syncRulesSaveBtn = () => {
    if (!btnSaveRules) return;
    const activeWsId = appStore.get()?.active_workspace_id;
    const ready = Boolean(activeWsId && rulesLoader.getLoadedWsId() === activeWsId);
    btnSaveRules.disabled = !ready;
    btnSaveRules.textContent = rulesDirty ? '保存项目规矩 *' : '保存项目规矩';
  };
  const syncRulePresetCheckboxes = () => {
    const activeSet = parseIgnorePatternSet(rulesIgnoreInput?.value ?? '');
    document.querySelectorAll<HTMLInputElement>('.ignore-preset-cb').forEach((cb) => {
      cb.checked = activeSet.has(cb.value);
    });
  };
  const renderRulesPayload = (payload: WorkspaceRulesPayload) => {
    if (rulesIgnoreInput) rulesIgnoreInput.value = payload.ignore_text;
    if (rulesMdInput) rulesMdInput.value = payload.rules_text;
    setTxt('rules-active-source', payload.active_rules_source ?? '未配置');
    rulesDirty = false;
    syncRulePresetCheckboxes();
    syncRulesSaveBtn();
  };
  const rulesLoader = createWorkspaceRulesLoader({
    getWorkspaceRules: ipc.getWorkspaceRules,
    saveWorkspaceRules: ipc.saveWorkspaceRules,
    getActiveWorkspaceId: () => appStore.get()?.active_workspace_id ?? '',
    onRender: renderRulesPayload,
    onError: (e) => { syncRulesSaveBtn(); failMsg('读取规矩失败')(e); },
  });

  const presetsGrid = byId('ignore-presets-grid');
  if (presetsGrid) {
    for (const pat of ['node_modules/', 'target/', 'dist/', '.git/', '.venv/', '*.log', '*.sqlite', 'secrets/']) {
      const lbl = mk('label', 'preset-chip');
      const cb = mk('input', 'ignore-preset-cb');
      cb.type = 'checkbox';
      cb.value = pat;
      evOn(cb, 'change', () => {
        if (rulesIgnoreInput) rulesIgnoreInput.value = toggleIgnorePresetText(rulesIgnoreInput.value, cb.value, cb.checked);
        rulesDirty = true;
        syncRulesSaveBtn();
      });
      lbl.append(cb, mk('span', undefined, pat));
      presetsGrid.append(lbl);
    }
  }
  evOn(rulesIgnoreInput, 'input', () => { rulesDirty = true; syncRulePresetCheckboxes(); syncRulesSaveBtn(); });
  evOn(rulesMdInput, 'input', () => { rulesDirty = true; syncRulesSaveBtn(); });
  evOn(byId('rules-accordion'), 'toggle', (ev) => {
    const details = ev.currentTarget;
    if (details instanceof HTMLDetailsElement && details.open && isTauriRuntime()) void rulesLoader.load(!rulesDirty);
  });
  onClick('btn-save-rules', () => {
    if (!btnSaveRules || btnSaveRules.disabled) return;
    btnSaveRules.disabled = true;
    void rulesLoader.save(rulesIgnoreInput?.value ?? '', rulesMdInput?.value ?? '').then((p) => {
      if (p) toast('已保存项目规矩');
    }).catch(failMsg('保存失败')).finally(syncRulesSaveBtn);
  });

  document.querySelectorAll<HTMLButtonElement>('.export-btn').forEach((btn) => {
    evOn(btn, 'click', () => {
      const fmt = btn.dataset.exportFormat;
      const periodVal = selExportPeriod?.value;
      if (!isExportFormat(fmt) || !isUsagePeriodKey(periodVal)) return;
      if (!isTauriRuntime()) return toast('账单导出需在桌面运行时使用');
      void ipc.exportUsageReport(fmt, periodVal).then((res) => {
        if (res.saved_path) toast(`已导出 ${fmt.toUpperCase()} 账单至 ${basenameOfPath(res.saved_path)}`);
      }).catch(failMsg('导出失败'));
    });
  });

  const refreshLogs = async () => {
    if (!rawLogBox) return;
    if (!isTauriRuntime()) { rawLogBox.textContent = '浏览器静态预览模式无运行日志'; return; }
    try {
      const lines = await ipc.getRecentLogs();
      rawLogBox.textContent = lines.length > 0 ? lines.join('\n') : '暂无运行日志';
      rawLogBox.scrollTop = rawLogBox.scrollHeight;
    } catch (e) {
      rawLogBox.textContent = `加载日志失败：${formatIpcError(e)}`;
    }
  };
  evOn(byId('log-details'), 'toggle', (ev) => {
    const details = ev.currentTarget;
    if (details instanceof HTMLDetailsElement && details.open) void refreshLogs();
  });
  onClick('btn-refresh-logs', () => void refreshLogs());
  onClick('btn-open-log-dir', () => void ipc.openPathInExplorer('logs').catch(fail));
  onClick('btn-copy-diag', () => {
    if (!isTauriRuntime()) return toast('仅桌面端支持导出诊断摘要');
    void ipc.exportRedactedDiagnostics(diagOutput?.textContent || null).then((text) =>
      bridgeCtrl.copyWithToast(text, '已复制脱敏诊断摘要（所有密码均已隐藏）', false, byId('btn-copy-diag')),
    ).catch(failMsg('生成诊断摘要失败'));
  });
  onClick('btn-export-diag-bundle', () => void routerCtrl.exportDiag());
  onClick('btn-check-update', () => {
    void triggerManualUpdateCheck();
  });

  if (selUpdatePolicy) evOn(selUpdatePolicy, 'change', () => {
    const val = selUpdatePolicy.value;
    if (val !== 'auto' && val !== 'notify' && val !== 'off') return;
    if (isTauriRuntime()) {
      void ipc.saveSettings({ update_policy: val }).then((snap) => {
        coreCtrl.commit(snap);
        toast(val === 'off' ? '已关闭自动检查更新' : val === 'auto' ? '已设为自动检查并提示升级' : '已设为发现新版本提醒');
      }).catch(failMsg('保存更新策略失败'));
    }
  });

  const PROFILE_LABELS: Readonly<Record<OnboardingProfile, string>> = {
    quota: '看额度和花费',
    bridge: '让 AI 安全操作文件夹',
    full: '两个都要',
  };
  if (selOnboardingProfile) evOn(selOnboardingProfile, 'change', () => {
    const val = selOnboardingProfile.value;
    if (val !== 'quota' && val !== 'bridge' && val !== 'full') return;
    window.dispatchEvent(new CustomEvent<OnboardingProfile>('axon:onboarding-profile-changed', { detail: val }));
    if (isTauriRuntime()) {
      void ipc.saveSettings({ onboarding_profile: val }).then((snap) => {
        coreCtrl.commit(snap);
        toast(`已切换首页场景为「${PROFILE_LABELS[val]}」`);
      }).catch(failMsg('保存使用场景失败'));
    }
  });

  if (selUiLocale) evOn(selUiLocale, 'change', () => {
    const val = normalizeLocale(selUiLocale.value);
    void setLocale(val).then(() => {
      const msg = val === 'en' ? 'Language switched to English' : '已切换为简体中文';
      if (isTauriRuntime()) coreCtrl.runSnap(ipc.saveSettings({ ui_locale: val }), msg, '保存界面语言失败');
      else toast(msg);
    });
  });

  onClick('btn-save-shortcut', () => {
    const val = inputToggleShortcut?.value.trim() || 'Ctrl+Shift+Space';
    void ipc.setToggleShortcut(val).then((snap) => {
      coreCtrl.commit(snap);
      toast(`全局呼出快捷键已设为 ${val}`);
    }).catch(failMsg('快捷键设置失败'));
  });

  if (selDefaultPeriod) evOn(selDefaultPeriod, 'change', () => {
    const val = selDefaultPeriod.value;
    if (!isUsagePeriodKey(val)) return;
    quotaStore.setPeriod(val);
    homeCtrl.renderOver();
    homeCtrl.renderCli();
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.updateMonitorConfig({ default_period: val }));
  });
  if (selCurrency) evOn(selCurrency, 'change', () => homeCtrl.applyCur(selCurrency.value === 'USD' ? 'USD' : 'CNY'));
  if (selRefreshInterval) evOn(selRefreshInterval, 'change', () => {
    const sec = Number(selRefreshInterval.value) || 60;
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.updateMonitorConfig({ refresh_interval_sec: sec }));
  });
  if (selRelayPercent) evOn(selRelayPercent, 'change', () => {
    const pct = Number(selRelayPercent.value) || 100;
    if (isTauriRuntime()) {
      void ipc.updateMonitorConfig({ relay_price_percent: pct }).then((snap) => coreCtrl.commit(snap)).then(() => {
        toast(`已调整费用折算比例为 ${pct}%`);
        return homeCtrl.refreshMon(false);
      }).catch(fail);
    }
  });
  if (optCredScan) evOn(optCredScan, 'change', () => {
    const allow = optCredScan.checked;
    if (isTauriRuntime()) {
      void ipc.updateMonitorConfig({ allow_third_party_cred_scan: allow }).then((snap) => coreCtrl.commit(snap)).then(() => {
        toast(allow ? '已允许扫描本机 AI 客户端额度' : '已关闭本机额度读取');
        if (allow) homeCtrl.forceScan();
        else void ipc.refreshLimits(null).then((limits) => {
          quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
          homeCtrl.renderLim();
          homeCtrl.renderCreds();
        }).catch(fail);
      }).catch(fail);
    }
  });

  if (optEdgeDock) evOn(optEdgeDock, 'change', () => {
    const enabled = optEdgeDock.checked;
    setHid('edge-dock-side-row', !enabled);
    const side: 'left' | 'right' = selEdgeDockSide?.value === 'left' ? 'left' : 'right';
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.setEdgeDock(enabled, side), enabled ? '已开启侧边停靠条' : '已关闭侧边停靠条');
  });
  if (selEdgeDockSide) evOn(selEdgeDockSide, 'change', () => {
    const side: 'left' | 'right' = selEdgeDockSide.value === 'left' ? 'left' : 'right';
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.setEdgeDock(optEdgeDock?.checked ?? false, side));
  });

  const bindBoolCfg = (
    el: HTMLInputElement | null,
    key: 'auto_approve_readonly_cmds' | 'auto_approve_normal_writes' | 'auto_connect' | 'show_ball' | 'task_watchdog_enabled' | 'task_watchdog_sound' | 'keep_awake_on_tunnel',
  ) => {
    if (el) evOn(el, 'change', () => bridgeCtrl.saveCfg({ [key]: el.checked }));
  };
  bindBoolCfg(optKeepAwake, 'keep_awake_on_tunnel');
  bindBoolCfg(optAutoRo, 'auto_approve_readonly_cmds');
  bindBoolCfg(optAutoWrite, 'auto_approve_normal_writes');
  bindBoolCfg(optAutoConnect, 'auto_connect');
  bindBoolCfg(optShowBall, 'show_ball');
  bindBoolCfg(optTaskWatchdog, 'task_watchdog_enabled');
  bindBoolCfg(optTaskWatchdogSound, 'task_watchdog_sound');

  const commitBudget = () => {
    const raw = Number(inputDailyBudget?.value ?? 0);
    const amount = Number.isFinite(raw) && raw > 0 ? Math.round(raw) : 0;
    const cur = selBudgetCurrency?.value === 'USD' ? 'USD' : 'CNY';
    bridgeCtrl.saveCfg({ daily_budget_amount: amount, daily_budget_currency: cur });
  };
  evOn(inputDailyBudget, 'change', commitBudget);
  evOn(selBudgetCurrency, 'change', commitBudget);

  const renderMenuShortcutsEditor = (items?: MenuShortcutItem[]) => {
    if (Array.isArray(items)) currentMenuShortcuts = items.slice(0, MAX_MENU_SHORTCUTS);
    setTxt('ball-menu-shortcuts-count', `已选 ${currentMenuShortcuts.length} 项`);
    setTxt('cc-count-pill', `${currentMenuShortcuts.length} / ${MAX_MENU_SHORTCUTS}`);

    const activeGrid = byId('cc-active-grid');
    if (activeGrid) {
      activeGrid.replaceChildren();
      if (currentMenuShortcuts.length === 0) {
        activeGrid.append(mk('div', 'cc-active-empty', '还没有快捷项，点击下方工具即可快速加入'));
      } else {
        currentMenuShortcuts.forEach((item, idx) => {
          const tile = mk('div', 'cc-active-tile');
          tile.title = item.kind === 'builtin' ? item.label : `${item.label}（${item.target}）`;
          const ico = mk('span', 'cc-tile-icon');
          ico.innerHTML = ccIconSvg(item);
          const ctrls = mk('div', 'cc-tile-ctrls');
          const addSwap = (dir: -1 | 1, glyph: string, ttl: string) => {
            const b = mkBtn('cc-mini-act', glyph);
            b.title = ttl;
            evOn(b, 'click', () => {
              const copy = [...currentMenuShortcuts];
              [copy[idx + dir], copy[idx]] = [copy[idx], copy[idx + dir]];
              saveMenuShortcuts(copy);
            });
            ctrls.append(b);
          };
          if (idx > 0) addSwap(-1, '‹', '前移');
          if (idx < currentMenuShortcuts.length - 1) addSwap(1, '›', '后移');
          const del = mkBtn('cc-mini-act is-del', '×');
          del.title = '从右键菜单移除';
          evOn(del, 'click', () => saveMenuShortcuts(currentMenuShortcuts.filter((_, i) => i !== idx)));
          ctrls.append(del);
          tile.append(ico, mk('span', 'cc-tile-label', item.label), ctrls);
          activeGrid.append(tile);
        });
      }
    }

    const libGrid = byId('cc-library-grid');
    if (libGrid) {
      libGrid.replaceChildren();
      for (const tool of CONTROL_CENTER_LIBRARY) {
        const selectedIdx = currentMenuShortcuts.findIndex((x) => x.kind === 'builtin' && x.target === tool.target);
        const isSelected = selectedIdx >= 0;
        const card = mkBtn(`cc-lib-card${isSelected ? ' is-selected' : ''}`);
        const ico = mk('span', 'cc-tile-icon');
        ico.innerHTML = ccIconSvg({ kind: 'builtin', target: tool.target });
        const text = mk('span', 'cc-lib-text');
        text.append(mk('span', 'cc-lib-name', tool.label), mk('span', 'cc-lib-desc', tool.desc));
        const badge = mk('span', 'cc-lib-badge', isSelected ? undefined : '+');
        if (isSelected) badge.append(renderIcon('check', { size: 12 }));
        card.append(ico, text, badge);
        evOn(card, 'click', () => {
          if (isSelected) return saveMenuShortcuts(currentMenuShortcuts.filter((_, i) => i !== selectedIdx));
          if (currentMenuShortcuts.length >= MAX_MENU_SHORTCUTS) {
            return toast(`右键菜单最多放 ${MAX_MENU_SHORTCUTS} 项，点上方 × 移除后再加`);
          }
          saveMenuShortcuts([
            ...currentMenuShortcuts,
            { id: `b_${tool.target.slice(0, 12)}_${Date.now().toString(36).slice(-3)}`, label: tool.label, kind: 'builtin', target: tool.target },
          ]);
        });
        libGrid.append(card);
      }
    }
  };

  const saveMenuShortcuts = (next: MenuShortcutItem[]) => {
    currentMenuShortcuts = next.slice(0, MAX_MENU_SHORTCUTS);
    renderMenuShortcutsEditor(currentMenuShortcuts);
    bridgeCtrl.saveCfg({ ball_menu_shortcuts: currentMenuShortcuts });
  };

  const openMenuEditorModal = () => {
    closeMenus();
    renderMenuShortcutsEditor();
    if (menuEditorModal) {
      if (menuEditorModal.hidden && document.activeElement instanceof HTMLElement) {
        lastMenuEditorTriggerEl = document.activeElement;
      }
      menuEditorModal.hidden = false;
      byId('btn-close-menu-editor')?.focus();
    }
  };

  const closeMenuEditorModal = () => {
    if (menuEditorModal && !menuEditorModal.hidden) {
      menuEditorModal.hidden = true;
      if (lastMenuEditorTriggerEl?.isConnected) {
        lastMenuEditorTriggerEl.focus();
        lastMenuEditorTriggerEl = null;
      }
    } else if (menuEditorModal) {
      menuEditorModal.hidden = true;
    }
    if (ccUrlDrawer) ccUrlDrawer.hidden = true;
    btnCcToggleUrl?.classList.remove('is-open');
  };

  onClick('btn-open-menu-editor', openMenuEditorModal);
  onClick('btn-close-menu-editor', closeMenuEditorModal);
  onClick('btn-reset-menu-shortcuts', () => {
    saveMenuShortcuts([...DEFAULT_MENU_SHORTCUTS]);
    toast('已恢复默认 4 项实用快捷菜单');
  });

  const appendMenuShortcut = (kind: 'path' | 'url', label: string, target: string): boolean => {
    if (currentMenuShortcuts.length >= MAX_MENU_SHORTCUTS) {
      toast(`右键菜单最多放 ${MAX_MENU_SHORTCUTS} 项，请先点 × 移除一项`);
      return false;
    }
    saveMenuShortcuts([
      ...currentMenuShortcuts,
      { id: `${kind === 'path' ? 'p' : 'u'}_${Date.now().toString(36)}`, label, kind, target },
    ]);
    return true;
  };
  const pickLocalShortcut = (mode: 'app' | 'folder') => {
    if (currentMenuShortcuts.length >= MAX_MENU_SHORTCUTS) {
      return toast(`右键菜单最多放 ${MAX_MENU_SHORTCUTS} 项，请先点 × 移除一项`);
    }
    void ipc.pickShortcutTarget(mode).then((picked) => {
      if (picked && appendMenuShortcut('path', picked.label, picked.path)) toast(`已加入「${picked.label}」`);
    }).catch(fail);
  };
  onClick('btn-cc-pick-app', () => pickLocalShortcut('app'));
  onClick('btn-cc-pick-folder', () => pickLocalShortcut('folder'));

  if (btnCcToggleUrl) evOn(btnCcToggleUrl, 'click', () => {
    if (!ccUrlDrawer) return;
    const willOpen = ccUrlDrawer.hidden;
    ccUrlDrawer.hidden = !willOpen;
    btnCcToggleUrl.classList.toggle('is-open', willOpen);
    if (willOpen) (byId('input-cc-url-label') as HTMLInputElement | null)?.focus();
  });

  document.querySelectorAll<HTMLButtonElement>('.cc-preset-chip').forEach((chip) => {
    evOn(chip, 'click', () => {
      const lbIn = byId('input-cc-url-label') as HTMLInputElement | null;
      const hrefIn = byId('input-cc-url-href') as HTMLInputElement | null;
      if (lbIn) lbIn.value = chip.dataset.urlLabel ?? '';
      if (hrefIn) hrefIn.value = chip.dataset.urlHref ?? '';
    });
  });

  onClick('btn-cc-save-url', () => {
    const lbIn = byId('input-cc-url-label') as HTMLInputElement | null;
    const hrefIn = byId('input-cc-url-href') as HTMLInputElement | null;
    const label = (lbIn?.value ?? '').trim();
    let href = (hrefIn?.value ?? '').trim();
    if (!href) return toast('请先粘贴或点选一个网址');
    if (!/^https?:\/\//i.test(href)) href = `https://${href}`;
    const finalLabel = label || href.replace(/^https?:\/\/(www\.)?/i, '').split('/')[0].slice(0, 12);
    if (!appendMenuShortcut('url', finalLabel, href)) return;
    if (lbIn) lbIn.value = '';
    if (hrefIn) hrefIn.value = '';
    if (ccUrlDrawer) ccUrlDrawer.hidden = true;
    btnCcToggleUrl?.classList.remove('is-open');
    toast(`已加入网址「${finalLabel}」`);
  });

  if (optAutoReconnect) evOn(optAutoReconnect, 'change', () => {
    if (isTauriRuntime()) coreCtrl.runSnap(ipc.setAutoReconnectTunnel(optAutoReconnect.checked));
  });
  if (optAutostart) evOn(optAutostart, 'change', () => {
    void ipc.setAutostart(optAutostart.checked).then((en) => {
      optAutostart.checked = en;
      toast(en ? '已开启自启' : '已关闭自启');
    }).catch(fail);
  });
  const syncStealth = () => {
    void ipc.setBallStealthOptions({
      edge_peek: optEdgePeek?.checked ?? false,
      hide_fullscreen: optHideFs?.checked ?? true,
      capture_stealth: optStealth?.checked ?? false,
      smart_avoid: appStore.get()?.config.stealth.smart_avoid ?? true,
    }).catch(fail);
  };
  for (const el of [optEdgePeek, optHideFs, optStealth]) evOn(el, 'change', syncStealth);

  onClick('btn-start-oauth', () => {
    void ipc.startOAuthPairing(300).then((r) => {
      setTxt('oauth-pin-badge', `配对码: ${r.pin} (${r.expires_in_secs}s)`);
      setHid('oauth-pin-badge', false);
    }).catch(fail);
  });
  for (const id of ['link-whats-new', 'sidebar-link-whats-new']) {
    onClick(id, (e) => {
      e.preventDefault();
      closeSettingsDrawer();
      routerCtrl.goView('home');
      openWhatsNewCard();
    });
  }
  for (const id of ['link-open-log', 'sidebar-link-open-log']) {
    onClick(id, (e) => { e.preventDefault(); void ipc.openPathInExplorer('logs').catch(fail); });
  }
  for (const id of ['link-reset-token', 'sidebar-link-reset-token']) {
    onClick(id, async (e) => {
      e.preventDefault();
      if (await askConfirm('重置后旧连接地址立刻失效，确定继续？', '确认重置')) {
        void ipc.resetMcpToken().then((snap) => { coreCtrl.commit(snap); toast('连接密码已重置'); }).catch(fail);
      }
    });
  }
  for (const id of ['link-quit', 'sidebar-link-quit']) {
    onClick(id, (e) => { e.preventDefault(); void ipc.quitApp(); });
  }
  for (const id of ['link-repo', 'sidebar-link-repo']) {
    onClick(id, (e) => {
      e.preventDefault();
      void ipc.openExternalUrl('https://github.com/ningmengningmeng233-sys/Axon').catch(fail);
    });
  }

  ctx.unlisteners.push(
    attachSlidingIndicator(byId('period-tabs'), '.period-pill', 'active'),
    attachSlidingIndicator(byId('btn-toggle-currency'), '.currency-seg-btn', 'active'),
    attachSlidingIndicator(byId('window-behavior-seg'), '.seg-btn', 'active'),
    attachSlidingIndicator(byId('seg-ball-size'), '.seg-btn', 'active'),
    attachSlidingIndicator(byId('settings-nav-list'), '.settings-nav-item', 'active'),
  );
  bindGroupKeyNav(byId('period-tabs'), '.period-pill');
  bindGroupKeyNav(byId('btn-toggle-currency'), '.currency-seg-btn');
  bindGroupKeyNav(byId('window-behavior-seg'), '.seg-btn');
  bindGroupKeyNav(byId('seg-ball-size'), '.seg-btn');
  bindGroupKeyNav(byId('orb-usage-demo'), '.orb-tier-btn');
  bindGroupKeyNav(byId('settings-nav-list'), '.settings-nav-item', true);

  evOn(document, 'click', closeMenus);
  evOn(window, 'blur', closeMenus);
  evOn(document.querySelector('.titlebar'), 'pointerdown', (ev) => {
    if (ev.target instanceof Element && ev.target.closest('.skin-picker-wrap')) return;
    closeMenus();
  });

  evOn(window, 'keydown', (e: KeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      closeMenus();
      routerCtrl.cmdToggle();
      return;
    }
    if (e.key !== 'Escape') return;
    if (routerCtrl.cmdIsOpen()) return routerCtrl.cmdClose();
    if (routerCtrl.isHubOpen()) return routerCtrl.closeHub();
    if (menuEditorModal && !menuEditorModal.hidden) return closeMenuEditorModal();
    closeMenus();
    closeSettingsDrawer();
  });

  const renderSetSnap = (snap: AppStateSnapshot) => {
    const cfg = snap.config;
    const monitorCfg: MonitorConfig = cfg.monitor ?? DEFAULT_MONITOR_CONFIG;
    const normPeriod = (p?: string): UsagePeriodKey =>
      p === 'week' ? 'last7d' : p === 'month' ? 'last30d' : isUsagePeriodKey(p) ? p : 'today';
    const defPeriod = normPeriod(monitorCfg.default_period);
    quotaStore.setCurrency(monitorCfg.currency ?? 'CNY');
    if (!s.uPer) quotaStore.setPeriod(defPeriod);
    homeCtrl.syncCur();
    if (selDefaultPeriod) selDefaultPeriod.value = defPeriod;
    if (selRefreshInterval) selRefreshInterval.value = String(monitorCfg.refresh_interval_sec ?? 60);
    if (selRelayPercent) selRelayPercent.value = String(monitorCfg.relay_price_percent ?? 100);
    setChk(optCredScan, monitorCfg.allow_third_party_cred_scan ?? true);
    if (selExportPeriod) selExportPeriod.value = defPeriod === 'today' ? 'last30d' : defPeriod;

    if (inputToggleShortcut) inputToggleShortcut.value = cfg.toggle_panel_shortcut || 'Ctrl+Shift+Space';
    setTxt('summary-general', cfg.toggle_panel_shortcut || 'Ctrl+Shift+Space');
    syncUpdatePolicyUi(cfg.update_policy ?? snap.update_policy ?? 'notify');
    if (selOnboardingProfile) {
      const prof = cfg.onboarding_profile ?? snap.onboarding_profile ?? 'full';
      selOnboardingProfile.value = prof === 'quota' || prof === 'bridge' || prof === 'full' ? prof : 'full';
    }
    const rawLocale = cfg.ui_locale ?? snap.ui_locale;
    if (selUiLocale) selUiLocale.value = rawLocale ? normalizeLocale(rawLocale) : getLocale();
    syncConfigLocale(rawLocale);
    setChk(optKeepAwake, cfg.keep_awake_on_tunnel ?? true);
    setChk(optEdgeDock, Boolean(cfg.edge_dock_enabled));
    setHid('edge-dock-side-row', !cfg.edge_dock_enabled);
    if (selEdgeDockSide) selEdgeDockSide.value = cfg.edge_dock_side ?? 'right';

    setChk(optAutoRo, snap.auto_approve_readonly_cmds);
    setChk(optAutoWrite, snap.auto_approve_normal_writes);
    setChk(optAutoConnect, cfg.auto_connect);
    setChk(optAutoReconnect, cfg.auto_reconnect_tunnel ?? true);
    setChk(optShowBall, cfg.show_ball);
    setChk(optTaskWatchdog, cfg.task_watchdog_enabled ?? true);
    setChk(optTaskWatchdogSound, cfg.task_watchdog_sound ?? true);
    if (inputDailyBudget && document.activeElement !== inputDailyBudget) {
      inputDailyBudget.value = cfg.daily_budget_amount && cfg.daily_budget_amount > 0 ? String(cfg.daily_budget_amount) : '';
    }
    if (selBudgetCurrency) selBudgetCurrency.value = cfg.daily_budget_currency === 'USD' ? 'USD' : 'CNY';
    renderMenuShortcutsEditor(cfg.ball_menu_shortcuts);
    setChk(optEdgePeek, cfg.stealth.edge_peek);
    setChk(optHideFs, cfg.stealth.hide_fullscreen);
    setChk(optStealth, cfg.stealth.capture_stealth);

    const oauthList = byId('oauth-client-list');
    if (oauthList) {
      oauthList.replaceChildren();
      for (const client of snap.oauth_clients) {
        const li = mk('li', 'row-between');
        const revBtn = mkBtn('micro-btn', '吊销');
        evOn(revBtn, 'click', () => void ipc.revokeOAuthClient(client.client_id).then(() => coreCtrl.refresh()).catch(fail));
        li.append(mk('span', 'small', `${client.name} (${client.read_only ? '仅只读' : '允许写入'})`), revBtn);
        oauthList.append(li);
      }
    }
    homeCtrl.renderCreds();
  };
  const invRules = (wsId: string) => {
    const wsChanged = wsId !== rulesLoader.getLoadedWsId();
    rulesLoader.invalidateForWorkspace(wsId);
    if (wsChanged) {
      rulesDirty = false;
      syncRulesSaveBtn();
    }
  };
  registerSettingsCtrl({
    closeMenus,
    openSetDrawer: openSettingsDrawer,
    closeSetDrawer: closeSettingsDrawer,
    syncSetSplit: syncSettingsSplitState,
    openSetGroup: openSettingsGroup,
    openMenuEd: openMenuEditorModal,
    closeMenuEd: closeMenuEditorModal,
    renderSetSnap,
    invRules,
  });
}

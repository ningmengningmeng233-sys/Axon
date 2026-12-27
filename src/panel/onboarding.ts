import {
  DEFAULT_HOME_MODULE_PREFS,
  ipc,
  isTauriRuntime,
  type AppStateSnapshot,
  type HomeModulePref,
  type OnboardingProfile,
} from '../shared/ipc.ts';
import { byId, evOn, normalizeHomeModules } from '../shared/format.ts';
import { appStore, coreCtrl, homeCtrl, selectById, toast } from './ctx.ts';

export const ONBOARDING_DONE_KEY = 'axon.v2.onboardingDone';
export const POSITIONING_TAGLINE = '中文用户的 AI 额度总管 + 本地安全连接器';

export interface LegacyConfigInput {
  active_workspace?: string | null;
  recent_workspaces?: ReadonlyArray<unknown> | null;
  onboarding_profile?: string | null;
  monitor?: {
    home_modules?: ReadonlyArray<HomeModulePref> | null;
    custom_api_plans?: ReadonlyArray<unknown> | null;
    enabled_limit_providers?: ReadonlyArray<string> | null;
  } | null;
}

const PROFILE_LABELS: Readonly<Record<OnboardingProfile, string>> = {
  quota: '看额度和花费',
  bridge: '让 AI 安全操作文件夹',
  full: '两个都要',
};

export function isOnboardingProfile(value: unknown): value is OnboardingProfile {
  return value === 'quota' || value === 'bridge' || value === 'full';
}

function hasCustomHomePrefs(prefs?: ReadonlyArray<HomeModulePref> | null): boolean {
  if (!Array.isArray(prefs) || prefs.length === 0) return false;
  const norm = normalizeHomeModules(prefs);
  if (norm.some((m) => !m.visible)) return true;
  return norm.some((m, idx) => m.id !== DEFAULT_HOME_MODULE_PREFS[idx]?.id);
}

export function isLegacyUserConfig(
  cfg?: LegacyConfigInput | null,
  homePrefs?: ReadonlyArray<HomeModulePref> | null,
): boolean {
  if (!cfg) return hasCustomHomePrefs(homePrefs);
  if (isOnboardingProfile(cfg.onboarding_profile)) return true;
  if (typeof cfg.active_workspace === 'string' && cfg.active_workspace.trim().length > 0) return true;
  if (Array.isArray(cfg.recent_workspaces) && cfg.recent_workspaces.length > 0) return true;
  if (Array.isArray(cfg.monitor?.custom_api_plans) && cfg.monitor.custom_api_plans.length > 0) return true;
  if (Array.isArray(cfg.monitor?.enabled_limit_providers) && cfg.monitor.enabled_limit_providers.length > 0) return true;
  return hasCustomHomePrefs(homePrefs ?? cfg.monitor?.home_modules);
}

export function getModulePrefsForProfile(profile: OnboardingProfile): HomeModulePref[] {
  if (profile === 'quota') {
    return [
      { id: 'overview', visible: true },
      { id: 'limits', visible: true },
      { id: 'clients', visible: true },
      { id: 'heatmap', visible: true },
      { id: 'sessions', visible: false },
    ];
  }
  if (profile === 'bridge') {
    return [
      { id: 'sessions', visible: true },
      { id: 'overview', visible: true },
      { id: 'limits', visible: false },
      { id: 'clients', visible: false },
      { id: 'heatmap', visible: false },
    ];
  }
  return DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m }));
}

function readOnboardingDone(): string | null {
  try {
    return typeof localStorage !== 'undefined' ? localStorage.getItem(ONBOARDING_DONE_KEY) : null;
  } catch {
    return null;
  }
}

function saveOnboardingDone(profile: OnboardingProfile): void {
  try {
    if (typeof localStorage !== 'undefined') localStorage.setItem(ONBOARDING_DONE_KEY, profile);
  } catch {
    // Ignore restricted storage environments.
  }
}

const obState = {
  bound: false,
  evaluatedBoot: false,
  profile: 'full' as OnboardingProfile,
  moreExpanded: false,
  currentPrefs: DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m })),
};

function syncMoreToggleUi(): void {
  if (typeof document === 'undefined') return;
  const shell = byId('app-shell');
  if (shell) {
    shell.dataset.onboardingProfile = obState.profile;
    shell.classList.toggle('is-more-expanded', obState.moreExpanded);
  }
  const flow = byId('home-modules-flow');
  const btn = byId('home-more-toggle');
  if (!btn) return;
  if (flow && btn.parentNode === flow) flow.append(btn);

  const hiddenCards = obState.currentPrefs.filter((m) => !m.visible).length;
  const extraCount = hiddenCards + (obState.profile === 'quota' ? 1 : 0);
  if (extraCount <= 0) {
    btn.hidden = true;
    return;
  }
  btn.hidden = false;
  btn.setAttribute('aria-expanded', String(obState.moreExpanded));
  btn.textContent = obState.moreExpanded ? '收起更多功能' : `展开更多功能（已收纳 ${extraCount} 项）`;
}

function setMoreExpanded(expanded: boolean): void {
  obState.moreExpanded = expanded;
  const flow = byId('home-modules-flow');
  if (flow) {
    if (expanded) {
      flow.querySelectorAll<HTMLElement>('.home-card[data-module-id]').forEach((card) => {
        card.hidden = false;
      });
    } else {
      homeCtrl.applyMods(obState.currentPrefs);
    }
  }
  syncMoreToggleUi();
}

function setModalVisible(visible: boolean): void {
  const modal = byId('onboarding-modal');
  if (!modal) return;
  modal.hidden = !visible;
  if (visible) {
    modal.querySelector<HTMLButtonElement>('[data-onboarding-choice]')?.focus();
  }
}

export function applyOnboardingProfile(profile: OnboardingProfile, persist = false): void {
  const next: OnboardingProfile = isOnboardingProfile(profile) ? profile : 'full';
  const prefs = getModulePrefsForProfile(next);
  obState.profile = next;
  obState.moreExpanded = false;
  obState.currentPrefs = prefs.map((m) => ({ ...m }));
  obState.evaluatedBoot = true;

  homeCtrl.applyMods(prefs);
  homeCtrl.renderModPrefs();
  syncMoreToggleUi();
  setModalVisible(false);

  if (typeof document !== 'undefined') {
    const sel = selectById('sel-onboarding-profile');
    if (sel) sel.value = next;
  }

  if (persist) {
    saveOnboardingDone(next);
    if (isTauriRuntime()) {
      void ipc.saveSettings({ onboarding_profile: next }).catch(() => {});
      coreCtrl.runSnap(ipc.updateMonitorConfig({ home_modules: prefs }), undefined, '保存场景模式失败');
    }
  }
}

export function syncOnboardingFromSnapshot(snap: AppStateSnapshot): void {
  const cfg = snap.config;
  const homePrefs = normalizeHomeModules(cfg.monitor?.home_modules ?? DEFAULT_HOME_MODULE_PREFS);
  obState.currentPrefs = homePrefs;

  const saved = cfg.onboarding_profile ?? snap.onboarding_profile ?? null;
  if (isOnboardingProfile(saved)) {
    obState.profile = saved;
    obState.evaluatedBoot = true;
    setModalVisible(false);
    syncMoreToggleUi();
    return;
  }

  if (isLegacyUserConfig(cfg, cfg.monitor?.home_modules)) {
    obState.profile = 'full';
    obState.evaluatedBoot = true;
    setModalVisible(false);
    syncMoreToggleUi();
    return;
  }

  obState.profile = 'full';
  syncMoreToggleUi();
  if (!obState.evaluatedBoot && !readOnboardingDone()) {
    obState.evaluatedBoot = true;
    setModalVisible(true);
  }
}

export function initOnboarding(): void {
  if (typeof document === 'undefined' || obState.bound) return;
  obState.bound = true;

  const modal = byId('onboarding-modal');
  if (modal) {
    modal.querySelectorAll<HTMLButtonElement>('[data-onboarding-choice]').forEach((card) => {
      evOn(card, 'click', () => {
        const choice = card.dataset.onboardingChoice;
        if (!isOnboardingProfile(choice)) return;
        applyOnboardingProfile(choice, true);
        toast(`已切换为「${PROFILE_LABELS[choice]}」模式，随时可在设置中调整`);
      });
    });
    evOn(byId('btn-onboarding-skip'), 'click', () => {
      applyOnboardingProfile('full', true);
    });
  }

  evOn(byId('home-more-toggle'), 'click', () => {
    setMoreExpanded(!obState.moreExpanded);
  });

  evOn(byId('btn-bridge-toggle'), 'click', () => {
    if (obState.profile === 'quota' && !obState.moreExpanded) setMoreExpanded(true);
  });

  evOn(window, 'axon:onboarding-profile-changed', (ev: Event) => {
    const detail = (ev as CustomEvent<unknown>).detail;
    if (!isOnboardingProfile(detail)) return;
    saveOnboardingDone(detail);
    applyOnboardingProfile(detail, false);
    if (isTauriRuntime()) {
      coreCtrl.runSnap(
        ipc.updateMonitorConfig({ home_modules: getModulePrefsForProfile(detail) }),
        undefined,
        '同步首页模块失败',
      );
    }
  });

  const existing = appStore.get();
  if (existing) syncOnboardingFromSnapshot(existing);
  else syncMoreToggleUi();
}

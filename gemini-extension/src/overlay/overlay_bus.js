// @ts-check
/// <reference path="./overlay.d.ts" />
// 共享常量、状态工厂与轻量 EventTarget 事件总线

export const TRI_OPTIONS = [
  { value: "allow", labelKey: "overlay.tri.allow" },
  { value: "ask", labelKey: "overlay.tri.ask" },
  { value: "deny", labelKey: "overlay.tri.deny" },
];

export const STATUS_META = {
  pending: { labelKey: "overlay.status.pending", tone: "cobalt" },
  approved: { labelKey: "overlay.status.approved", tone: "ok" },
  running: { labelKey: "overlay.status.running", tone: "cobalt" },
  succeeded: { labelKey: "overlay.status.succeeded", tone: "ok" },
  failed: { labelKey: "overlay.status.failed", tone: "danger" },
  denied: { labelKey: "overlay.status.denied", tone: "danger" },
  cancelled: { labelKey: "overlay.status.cancelled", tone: "neutral" },
  interrupted: { labelKey: "overlay.status.interrupted", tone: "neutral" },
  expired: { labelKey: "overlay.status.expired", tone: "neutral" },
  stale: { labelKey: "overlay.status.stale", tone: "neutral" },
};

export const OWNER_NOTE_STATUS_META = {
  queued: { labelKey: "overlay.noteStatus.queued", tone: "cobalt" },
  unassigned: { labelKey: "overlay.noteStatus.unassigned", tone: "warn" },
  delivered: { labelKey: "overlay.noteStatus.delivered", tone: "ok" },
  cancelled: { labelKey: "overlay.noteStatus.cancelled", tone: "neutral" },
  expired: { labelKey: "overlay.noteStatus.expired", tone: "neutral" },
};

export const SESSION_MODE_OPTIONS = [
  { value: "inherit", labelKey: "overlay.sessionMode.inherit" },
  { value: "readonly", labelKey: "overlay.sessionMode.readonly" },
  { value: "ask", labelKey: "overlay.sessionMode.ask" },
  { value: "disabled", labelKey: "overlay.sessionMode.disabled" },
];

export const SESSION_MODE_BADGE_KEYS = {
  readonly: "overlay.sessionBadge.readonly",
  ask: "overlay.sessionBadge.ask",
  disabled: "overlay.sessionBadge.disabled",
};

export const POLICY_LINKS = [
  {
    labelKey: "overlay.policyLinkApps",
    href: "https://developers.google.com/connected-apps/connected-apps-policy",
  },
  {
    labelKey: "overlay.policyLinkGuidelines",
    href: "https://support.google.com/gemini/answer/18481641",
  },
];

export const SHUTTLE_Z = 2147483000;
export const DOCK_HANDOFF_KEY = "lingohub_gemini_dock_handoff_v1";
export const ACTIVATED_PATHS_KEY = "lingohub_gemini_activated_paths_v1";
export const DEACTIVATED_PATHS_KEY = "lingohub_gemini_deactivated_paths_v1";
export const DISMISSED_UPDATE_KEY = "lingohub_gemini_dismissed_update_v1";
export const ACTIVATE_MORPH_MS = 1150;
export const RECENT_CALL_FADE_MS = 1200;
export const CONSENT_CARD_SELECTOR = "remy-confirmation-card-v2, remy-confirmation-card, [data-preview-consent-card]";
export const MAX_INSTANT_CONSENT_CHECKS = 24;

/**
 * 创建基于原生 EventTarget 的极简总线，供浮层各模块解耦通信。
 * @returns {OverlayBus}
 */
export function createOverlayBus() {
  const target = new EventTarget();
  return {
    on(type, handler) {
      /** @param {Event} ev */
      const listener = (ev) => handler(/** @type {CustomEvent} */ (ev).detail);
      target.addEventListener(type, listener);
      return () => target.removeEventListener(type, listener);
    },
    emit(type, detail) {
      target.dispatchEvent(new CustomEvent(type, { detail }));
    },
  };
}

/**
 * 初始化浮层共享运行时状态对象。
 * @param {string} theme
 * @returns {OverlayState}
 */
export function createOverlayState(theme = "dark") {
  return {
    theme,
    dashboard: null,
    transportError: null,
    approvals: [],
    activities: [],
    activityNextCursor: null,
    loading: false,
    loadingMoreActivity: false,

    approvalIndex: 0,
    lastAnimatedApprovalId: null,
    cardMinimized: false,
    webConsentIndex: 0,
    webCardMinimized: false,
    lastAnimatedWebFp: null,
    diffExpandedIds: new Set(),
    decidingIds: new Set(),
    stoppingCallIds: new Set(),
    allowChoiceById: new Map(),
    allowMenuItemId: null,

    drawerTab: null,
    moreSettingsOpen: false,
    projectMenuOpen: false,
    islandExpanded: false,

    noteDraft: "",
    noteMode: "note",
    noteScope: "session",
    noteCid: "*",
    noteSubmitting: false,
    cancellingNoteIds: new Set(),
    sessionModeSaving: false,
    lastAnimatedDrawerTab: null,

    riskConfirm: null,
    workspaceAddForm: null,
    removingProjectConfirmId: null,
    removingProjectId: null,

    selectedConnectionId: "",
    selectedProjectId: "",
    policyDraft: null,
    policyBaseline: null,
    policyRevision: 0,
    policyDirty: false,
    policySaveState: "idle",
    policySaveMessage: "",
    policySaveCode: null,

    expandedLogIds: new Set(),

    skipWebConsent: false,
    connectorName: "",
    connectorNameDraft: "",
    activatingConnector: false,
    connectorDraftActive: false,
    activatedChatPaths: new Set(),
    deactivatedChatPaths: new Set(),
    pendingHomeActivatedAt: 0,
    connectorPicker: null,
    detectedConsentCards: [],
    handledCardEls: new WeakSet(),
    revealedCardEls: new WeakSet(),
    handledFingerprints: new Map(),

    activitySeeded: false,
    seenActivityIds: new Set(),
    lastToolCallSeeded: false,
    seenToolCallIds: new Set(),
    recentMcpCall: null,
    domMcpCalling: false,
    glowActiveSince: 0,
    lastGlowMeta: null,
    glowFade: null,
    activateMorph: null,
    noteCountDisplay: null,
    noteCountTone: "cobalt",
    noteCountTickAt: 0,
    dotAbsorbUntil: 0,
    updateInfo: null,
    updateChecking: false,
    dismissedUpdateVersion: "",
    toast: null,
  };
}

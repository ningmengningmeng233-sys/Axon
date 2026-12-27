declare module "*.css" {
  const cssText: string;
  export default cssText;
}

interface ExtensionStorageArea {
  get(keys: string | string[], cb?: (items: Record<string, unknown>) => void): Promise<Record<string, unknown>> | void;
  set(items: Record<string, unknown>, cb?: () => void): Promise<void> | void;
}

interface ExtensionRuntimeLike {
  id?: string;
  lastError?: { message?: string } | null;
  getURL?(path: string): string;
  getManifest?(): { version?: string };
}

interface ExtensionApiLike {
  runtime?: ExtensionRuntimeLike;
  storage?: {
    local?: ExtensionStorageArea;
    onChanged?: {
      addListener(fn: (changes: Record<string, { newValue?: unknown }>, areaName: string) => void): void;
      removeListener(fn: (changes: Record<string, { newValue?: unknown }>, areaName: string) => void): void;
    };
  };
}

interface OverlayConnection {
  id: string;
  label?: string;
}

interface OverlayProject {
  id: string;
  path?: string;
  isDefault?: boolean;
  tasks?: string[];
}

interface OverlayPlugin {
  id?: string;
  name?: string;
  description?: string;
  permissionKey: string;
  risk?: string;
}

interface OverlayPolicy {
  connectionId: string;
  read: string;
  write: string;
  delete: string;
  push: string;
  power: string;
  command?: string;
  commandAllowPrefixes?: string[];
  tasks: Record<string, string>;
  plugins: Record<string, string>;
  [key: string]: unknown;
}

interface OverlayPolicyEntry {
  projectId: string;
  revision?: number;
  policy?: Partial<OverlayPolicy>;
}

interface OverlayAllowOption {
  decision: string;
  label: string;
  hint?: string;
  description?: string;
  risk?: string;
}

interface OverlayApproval {
  id: string;
  status: string;
  action: string;
  actionLabel?: string;
  projectId?: string;
  summary?: string;
  command?: string;
  targets?: string[];
  diff?: string;
  risk?: string;
  sessionPath?: string;
  expiresAt?: string;
  allowOptions?: OverlayAllowOption[];
  [key: string]: unknown;
}

interface OverlayActivity {
  id: string;
  status: string;
  action: string;
  actionLabel?: string;
  projectId?: string;
  summary?: string;
  log?: string;
  risk?: string;
  sessionPath?: string;
  createdAt?: string;
}

interface OverlayOwnerNote {
  id: string;
  mode: string;
  scope?: string;
  cid?: string;
  from?: string;
  sessionPath?: string;
  status: string;
  text: string;
  deliveredTool?: string;
  createdAt?: string;
}

interface OverlaySession {
  cid?: string;
  path?: string;
  sessionPath?: string;
  mode?: string;
  title?: string;
  number?: number;
  name?: string;
}

interface OverlayActiveCall {
  id?: string;
  action?: string;
  tool?: string;
  summary?: string;
  command?: string;
  risk?: string;
  status?: string;
  stoppable?: boolean;
  approvalId?: string;
  sessionPath?: string;
  createdAt?: string;
}

interface OverlayDashboard {
  service?: { state?: string; origin?: string };
  enforcement?: string;
  uiLanguage?: string;
  pendingCount?: number;
  capabilities?: {
    policySave?: boolean;
    workspaceAdd?: boolean;
    workspaceRemove?: boolean;
    sessionModes?: boolean;
    sessionTickets?: boolean;
    commandPolicy?: boolean;
    uiLanguage?: boolean;
    revealPath?: boolean;
    sessionTitleSync?: boolean;
    [key: string]: unknown;
  };
  connections: OverlayConnection[];
  projects: OverlayProject[];
  plugins?: OverlayPlugin[];
  policies: OverlayPolicyEntry[];
  approvals?: OverlayApproval[];
  activities?: OverlayActivity[];
  ownerNotes?: OverlayOwnerNote[];
  sessions?: OverlaySession[];
  chatSessions?: OverlaySession[];
  activeCalls?: OverlayActiveCall[];
  lastToolCall?: OverlayActiveCall | null;
}

interface OverlayUpdateInfo {
  ok?: boolean;
  hasUpdate?: boolean;
  currentVersion?: string;
  latestVersion?: string;
  latestTag?: string;
  releaseUrl?: string;
  summary?: string;
}

interface OverlayConsentButtons {
  onceEl?: HTMLElement | null;
  unspecifiedEl?: HTMLElement | null;
  persistentEl?: HTMLElement | null;
  denyEl?: HTMLElement | null;
}

interface OverlayConsentCard {
  cardEl: HTMLElement;
  hideEl?: HTMLElement | null;
  fingerprint: string;
  title?: string;
  summary?: string;
  source?: string;
  isGemBanner?: boolean;
  detailText?: string;
  commandText?: string;
  detailToggleEl?: HTMLElement | null;
  choices?: { once: boolean; unspecified: boolean; persistent: boolean };
  connector?: string;
  toolName?: string;
  argsPreview?: string;
  risky?: boolean;
  buttons: OverlayConsentButtons;
  [key: string]: unknown;
}

interface OverlayMcpSignal {
  active: boolean;
  mode: string;
  risk: string;
  label: string | null;
  stopCallId?: string | null;
  fading?: boolean;
  fadeElapsedMs?: number;
  passiveGlow?: boolean;
}

interface OverlayDockRect {
  left: number;
  top: number;
  width: number;
}

interface OverlayShuttleState {
  active: boolean;
  targetIsHome: boolean;
  rafId: number;
  cx: number;
  y: number;
  w: number;
  startY: number;
  vcx: number;
  vy: number;
  vwVel: number;
  dirY: number;
  minSafeW: number;
  passedTarget: boolean;
  compactSwitched: boolean;
  lastTs: number;
  elapsedMs: number;
  holdFrames: number;
}

interface OverlayModesInfo {
  container: Element;
  refBtn?: Element | null;
}

interface OverlayMentionCandidate {
  section?: string;
  el: DomNodeLike;
  name: string;
  kind?: string;
  isBuiltin?: boolean;
  rawText?: string;
  isSkillFooter?: boolean;
  isAppFooter?: boolean;
  isFooterNav?: boolean;
}

interface WorkflowProgressStep {
  title: string;
  status: "pending" | "in_progress" | "done" | "skipped" | "failed";
}

interface WorkflowProgressState {
  id?: string;
  seq: number;
  title?: string;
  focus?: string;
  steps: WorkflowProgressStep[];
  active?: boolean;
  cleared?: boolean;
  updatedAt?: string;
}

interface WorkflowChoiceOption {
  value: string;
  label: string;
  description?: string;
}

interface WorkflowChoicePrompt {
  choiceId: string;
  id?: string;
  version: number;
  title?: string;
  question: string;
  options: WorkflowChoiceOption[];
  multiSelect?: boolean;
  allowCustom?: boolean;
  status: string;
  createdAt?: string;
  selectedValues?: string[];
  customText?: string;
}

interface WorkflowSnapshot {
  progress?: WorkflowProgressState | null;
  choices?: WorkflowChoicePrompt[];
}

interface ExtensionEnhancementsConfig {
  projectDockEnabled: boolean;
  autoTaskModeEnabled: boolean;
}

interface WorkflowCardsController {
  pollWorkflowState: () => Promise<void>;
  applyWorkflowSnapshot: (snapshot: unknown) => void;
  renderCards: () => HTMLElement[];
  destroy: () => void;
}

interface ProjectDockController {
  syncFromDashboard: () => void;
  setTheme: (nextTheme: string) => void;
  onRouteChange: (pathname: string) => void;
  getStatus: () => {
    config: ExtensionEnhancementsConfig;
    faulted: boolean;
    autoDisabledReason: string | null;
    observerActive: boolean;
  };
  destroy: () => void;
}

interface OverlayTransport {
  mode?: string;
  browserKind?: string;
  extensionId?: string;
  extensionVersion?: string;
  defaultConnectorName?: string;
  getDashboard(): Promise<OverlayDashboard>;
  listApprovals?(): Promise<{ items?: OverlayApproval[] }>;
  listActivity?(cursor?: string | null): Promise<{ items?: OverlayActivity[]; nextCursor?: string | null }>;
  decideApproval?(id: string, decision: string): Promise<OverlayApproval | null | undefined>;
  stopCall?(id: string): Promise<unknown>;
  enqueueNote?(text: string, mode?: string, cid?: string, options?: { scope?: string; sessionPath?: string }): Promise<unknown>;
  cancelNote?(id: string): Promise<{ note?: unknown } | null>;
  saveProjectPolicy?(
    projectId: string,
    policy: OverlayPolicy,
    expectedRevision: number
  ): Promise<{ revision?: number; policy?: Partial<OverlayPolicy> }>;
  addWorkspace?(
    path: string,
    name?: string,
    makeDefault?: boolean
  ): Promise<{ project?: OverlayProject; id?: string; isDefault?: boolean }>;
  removeWorkspace?(projectId: string): Promise<{ defaultProjectId?: string } | null | undefined>;
  setSessionMode?(cid: string, path: string, mode: string): Promise<unknown>;
  setSessionTitle?(cid: string, path: string, title: string): Promise<unknown>;
  chatTicket?(cid: string, key: string, token?: string | null, lookupOnly?: boolean): Promise<{ sessionToken?: string }>;
  revealPath?(path: string, projectId?: string): Promise<unknown>;
  setLanguage?(lang: string): Promise<unknown>;
  checkUpdate?(force?: boolean): Promise<OverlayUpdateInfo>;
  getDismissedUpdateVersion?(): Promise<string> | string;
  setDismissedUpdateVersion?(ver: string): Promise<void> | void;
  getSkipWebConsent?(): Promise<boolean> | boolean;
  setSkipWebConsent?(enabled: boolean): Promise<void> | void;
  onSkipWebConsentChange?(cb: (nextVal: unknown) => void): () => void;
  getConnectorName?(): Promise<string> | string;
  setConnectorName?(name: string): Promise<void> | void;
  onConnectorNameChange?(cb: (nextVal: unknown) => void): () => void;
  getWorkflowState?(): Promise<WorkflowSnapshot | null | undefined>;
  answerWorkflowChoice?(payload: {
    choiceId: string;
    version: number;
    selectedValues: string[];
    customText?: string;
  }): Promise<unknown>;
  cancelWorkflowChoice?(choiceIdOrPayload: string | { choiceId: string; version?: number }): Promise<unknown>;
  getEnhancements?(): Promise<ExtensionEnhancementsConfig | null | undefined> | ExtensionEnhancementsConfig;
  setEnhancements?(next: ExtensionEnhancementsConfig): Promise<void> | void;
  onEnhancementsChange?(cb: (next: ExtensionEnhancementsConfig) => void): () => void;
}

interface OverlayBus {
  on(type: string, handler: (detail: unknown) => void): () => void;
  emit(type: string, detail?: unknown): void;
}

interface OverlayState {
  theme: string;
  dashboard: OverlayDashboard | null;
  transportError: string | null;
  approvals: OverlayApproval[];
  activities: OverlayActivity[];
  activityNextCursor: string | null;
  loading: boolean;
  loadingMoreActivity: boolean;

  approvalIndex: number;
  lastAnimatedApprovalId: string | null;
  cardMinimized: boolean;
  webConsentIndex: number;
  webCardMinimized: boolean;
  lastAnimatedWebFp: string | null;
  diffExpandedIds: Set<string>;
  decidingIds: Set<string>;
  stoppingCallIds: Set<string>;
  allowChoiceById: Map<string, string>;
  allowMenuItemId: string | null;

  drawerTab: string | null;
  moreSettingsOpen: boolean;
  projectMenuOpen: boolean;
  islandExpanded: boolean;

  noteDraft: string;
  noteMode: string;
  noteScope: string;
  noteCid: string;
  noteSubmitting: boolean;
  cancellingNoteIds: Set<string>;
  sessionModeSaving: boolean;
  lastAnimatedDrawerTab: string | null;

  riskConfirm: { kind: string; checked: boolean } | null;
  workspaceAddForm: { path: string; name: string; makeDefault: boolean; submitting: boolean; error: string } | null;
  removingProjectConfirmId: string | null;
  removingProjectId: string | null;

  selectedConnectionId: string;
  selectedProjectId: string;
  policyDraft: OverlayPolicy | null;
  policyBaseline: string | null;
  policyRevision: number;
  policyDirty: boolean;
  policySaveState: string;
  policySaveMessage: string;
  policySaveCode: string | null;

  expandedLogIds: Set<string>;

  skipWebConsent: boolean;
  connectorName: string;
  connectorNameDraft: string;
  activatingConnector: boolean;
  connectorDraftActive: boolean;
  activatedChatPaths: Set<string>;
  deactivatedChatPaths: Set<string>;
  pendingHomeActivatedAt: number;
  connectorPicker: { candidates: string[]; draft: string; error: string } | null;
  detectedConsentCards: OverlayConsentCard[];
  handledCardEls: WeakSet<Element>;
  revealedCardEls: WeakSet<Element>;
  handledFingerprints: Map<string, number>;

  activitySeeded: boolean;
  seenActivityIds: Set<string>;
  lastToolCallSeeded: boolean;
  seenToolCallIds: Set<string>;
  recentMcpCall: {
    action: string;
    risk: string;
    summary: string;
    sessionPath: string | null;
    fadeAt: number;
    fadeMs: number;
    until: number;
  } | null;
  domMcpCalling: boolean;
  glowActiveSince: number;
  lastGlowMeta: { mode: string; risk: string } | null;
  glowFade: { mode: string; risk: string; startedAt: number } | null;
  activateMorph: { startedAt: number; durationMs: number } | null;
  noteCountDisplay: number | null;
  noteCountTone: string;
  noteCountTickAt: number;
  dotAbsorbUntil: number;
  updateInfo: OverlayUpdateInfo | null;
  updateChecking: boolean;
  dismissedUpdateVersion: string;
  toast: { text: string; tone: string } | null;
}

type DomNodeLike = Node & {
  tagName?: string;
  innerText?: string;
  hidden?: boolean;
  value?: string;
  selectionStart?: number | null;
  selectionEnd?: number | null;
  children?: HTMLCollection | NodeListOf<ChildNode> | Element[];
  click?(): void;
  focus?(): void;
  querySelector?(sel: string): Element | null;
  querySelectorAll?(sel: string): NodeListOf<Element>;
  getAttribute?(k: string): string | null;
  setAttribute?(k: string, v: string): void;
  hasAttribute?(k: string): boolean;
  removeAttribute?(k: string): void;
  getBoundingClientRect?(): DOMRect;
  closest?(sel: string): Element | null;
  matches?(sel: string): boolean;
  dispatchEvent?(ev: Event): boolean;
  setRangeText?(text: string, start: number, end: number, selectMode?: string): void;
  setSelectionRange?(start: number, end: number): void;
  remove?(): void;
};

type ComposerEditor = Element & {
  innerText?: string;
  hidden?: boolean;
  value?: string;
  selectionStart?: number | null;
  selectionEnd?: number | null;
  click?(): void;
  focus?(): void;
  setRangeText?(text: string, start: number, end: number, selectMode?: string): void;
  setSelectionRange?(start: number, end: number): void;
};

interface OverlayContext {
  bus: OverlayBus;
  state: OverlayState;
  transport: OverlayTransport;
  topHost: HTMLDivElement;
  bottomHost: HTMLDivElement;
  topShadow: ShadowRoot;
  topRoot: HTMLElement;
  bottomRoot: HTMLElement;
  particleLayer: HTMLElement;
  isDestroyed: () => boolean;
  isTrustedClick: (event?: Event | null) => boolean;
  fillChatTicketDraft: (editor: ComposerEditor, token: string, doc?: Document, options?: { headerMode?: boolean }) => void;
  getIslandHovered: () => boolean;
  clearIslandHoverTimer: () => void;
  showToast: (text: string, tone?: string) => void;
  setTheme: (nextTheme: string) => void;
  renderTop: () => void;
  renderBottom: (skipSync?: boolean) => void;
  renderAll: () => void;

  // Session sync & update
  defaultConnectorName: string;
  effectiveConnectorName: () => string;
  setConnectorName: (nextName: unknown) => void;
  setSkipWebConsent: (enabled: unknown) => void;
  localExtensionVersion: () => string;
  loadDismissedUpdateVersion: () => Promise<string>;
  saveDismissedUpdateVersion: (ver: string) => void;
  hasPendingUpdateBanner: () => boolean;
  checkForRepoUpdate: (options?: { force?: boolean; quiet?: boolean }) => Promise<OverlayUpdateInfo | null>;
  bindSentHomeTicket: (pathname: string) => void;
  fillCurrentChatTicket: (
    pathname: string,
    cid: string,
    fallbackDraftToken?: string | null,
    options?: { headerMode?: boolean }
  ) => Promise<unknown>;
  markChatPathActivated: (pathname: string) => void;
  unmarkChatPathActivated: (pathname: string) => void;
  currentChatSession: (dash?: OverlayDashboard | null) => OverlaySession | null;
  isConnectorActiveNow: () => boolean;
  commitPendingDraftActivation: () => void;
  syncConnectorActiveState: (shouldRender?: boolean) => void;
  triggerDeactivateConnector: () => void;
  triggerActivateConnector: (overrideName?: string) => Promise<void>;
  submitSessionMode: (mode: string) => Promise<void>;
  ensureRunningPoll: () => void;
  refreshAll: (resetDraft?: boolean, silent?: boolean) => Promise<void>;
  clearPendingHomeTicket: () => void;
  resetHomeDraftKey: () => void;

  // Policy
  syncPolicySelection: (forceReset?: boolean) => void;
  canEditPolicy: (dash?: OverlayDashboard | null) => boolean;
  canAddWorkspace: (dash?: OverlayDashboard | null) => boolean;
  canRemoveWorkspace: (dash?: OverlayDashboard | null) => boolean;
  openWorkspaceAddForm: () => void;
  submitWorkspaceAdd: () => Promise<void>;
  confirmRemoveWorkspace: (projectId: string) => Promise<void>;
  savePolicyObject: (policyObj: OverlayPolicy | null) => Promise<boolean>;
  applyApproveMode: () => Promise<void>;
  executeRiskConfirm: () => Promise<void>;

  // DOM probe
  syncHijackedCards: (cards: OverlayConsentCard[]) => void;
  safeClickHiddenCardButton: (card: OverlayConsentCard, btnEl: HTMLElement) => void;
  actOnWebConsentCard: (card: OverlayConsentCard, kind: string) => void;
  scanWebConsent: () => void;
  clearRevealablePathButtons: () => void;
  scanRevealablePaths: () => void;
  scanDomMcpActivity: () => boolean;

  // Interject queue
  triggerActivateMorph: () => void;
  triggerDotAbsorbFlash: () => void;
  launchNoteParticlesToDot: (sourceEl?: Element | null) => void;
  syncNoteCountDisplay: (actualCount: number, hasSteer?: boolean) => number;
  submitEnqueueNote: () => Promise<void>;
  submitCancelNote: (noteId: string) => Promise<void>;
  renderNotesDrawerBody: (dash: OverlayDashboard) => HTMLElement;
  isTypingInNoteInput: () => boolean;

  // Approval card
  activeApprovals: () => OverlayApproval[];
  submitDecision: (item: OverlayApproval, decision: string) => Promise<void>;
  submitStopCall: (callId: string) => Promise<void>;
  renderApprovalCard: () => HTMLElement | null;
  renderWebConsentCard: () => HTMLElement | null;
  renderConnectorPickerCard: () => HTMLElement | null;

  // Drawer views
  renderDrawer: () => HTMLElement | null;

  // Island & anchor
  applyIslandCompactInPlace: (compact: boolean) => boolean;
  setIslandExpanded: (nextExpanded: boolean) => void;
  syncAnchors: (forceRescan?: boolean) => void;
  scheduleTrack: (durationMs?: number, rescanFirst?: boolean) => void;
  cancelShuttle: () => void;
  snapshotBottomRect: () => OverlayDockRect | null;
  persistDockState: (rect: OverlayDockRect | null, isHome: boolean, force?: boolean) => void;
  restorePaddedContainer: () => void;
  restoreChatClearance: () => void;
  syncChatBottomClearance: () => void;
  getActiveMcpSignal: () => OverlayMcpSignal;
  triggerRecentMcpGlow: (
    action: string,
    risk?: string,
    durationMs?: number,
    summary?: string,
    sessionPath?: string | null
  ) => void;
  getLegacyRunningApproval: () => OverlayApproval | null;
  isCurrentSessionItem: (item?: { sessionPath?: string | null } | null) => boolean;
  getCachedPill: () => Element | null;
  isShuttleActive: () => boolean;
  getLastIsHomeMode: () => boolean;
  getLastPathname: () => string;
  openOrToggleDrawer: (tab: string) => void;
  closeDrawerWithSmoothIsland: () => void;
}

// eslint-disable-next-line no-var
declare var browser: ExtensionApiLike | undefined;
// eslint-disable-next-line no-var
declare var chrome: ExtensionApiLike | undefined;
// eslint-disable-next-line no-var
declare var __AXON_ACTIVE_DESTROY__: (() => void) | null | undefined;

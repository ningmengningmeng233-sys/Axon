# 组件、变体与可复用能力索引（自动生成）

> 解析引擎：`TypeScript Compiler AST v5.9.3` | 扫描源码文件数：`66`
> **防造轮子铁律**：新增组件或 Hook 前，必须先核对下表；优先通过新增 `variant / size / mode / slot` Props 扩展既有组件！

## 1. UI 组件与变体清单（共 0 个，按被复用频次排序）

_当前未检测到导出的前端组件。_

## 2. 自定义 Hooks 索引（共 0 处）

_当前未检测到导出的 `use*` Hooks。_

## 3. 高频共享模块与工具（共 35 处）

| 导出符号（前 6 项） | 引用次数 | 文件路径 |
| :--- | :---: | :--- |
| `getUsagePeriodLabel`, `finiteNumber`, `formatCompactTokens`, `formatExactTokens`, `formatMoneyFromUsd`, `formatReadableMoneyFromUsd` (+34) | 37 | `src/shared/format.ts` |
| `CUSTOM_SKIN_KEY`, `DISMISSED_VER_KEY`, `TOOL_LABELS`, `CH_META`, `PANEL_VIEW_ORDER`, `PANEL_VIEW_LABELS` (+42) | 14 | `src/panel/ctx.ts` |
| `localTodayKey`, `parseDateKeyUtcMs`, `shortDateMd`, `longDateZh`, `periodStartKey`, `filterEntriesByPeriod` (+16) | 12 | `src/shared/analytics.ts` |
| `renderIcon`, `renderIconHtml` | 12 | `src/shared/icons.ts` |
| `attachSlidingIndicator`, `attachHoldToConfirm`, `animateRollingText`, `flashCopySuccess`, `bindGroupKeyNav` | 12 | `src/shared/ui_moments.ts` |
| `escapeXml`, `movingAverageSeries`, `smoothLinePath`, `straightLinePath`, `svgRound`, `canonicalClientKey` (+31) | 8 | `src/dashboard/charts.ts` |
| `parseUnifiedDiffLines`, `formatCompactTokens`, `formatActivityTime`, `DiffLine`, `PERIOD_SCOPES`, `PANEL_VIEWS` (+29) | 8 | `src/panel/logic.ts` |
| `resolveBrandIconKey`, `renderBrandIconHtml`, `createBrandIconElement` | 8 | `src/shared/brand_icons.ts` |
| `LOCALE_STORAGE_KEY`, `LOCALE_ERROR_EVENT`, `normalizeLocale`, `getLocale`, `onLocaleChange`, `setLocaleLoaderForTest` (+8) | 8 | `src/shared/i18n/index.ts` |
| `THEME_PRESETS`, `hexToRgbTriplet`, `accentInk`, `isLightHex`, `resolveThemePreset`, `primeBackgroundCache` (+4) | 8 | `src/shared/themes.ts` |
| `SVG_NS`, `svgRound`, `escapeXml`, `mkSvg`, `straightLinePath`, `smoothLinePath` (+9) | 7 | `src/shared/chart_core.ts` |
| `PERIOD_LABELS`, `RANGE_OPTIONS`, `STATUS_TEXT`, `SOURCE_TEXT`, `state`, `dashPrefs` (+25) | 6 | `src/dashboard/ctx.ts` |
| `installBrandGuard` | 6 | `src/shared/brand_guard.ts` |
| `shouldUseCssRimFallback`, `clearRimCache`, `getRimCacheSize`, `isReducedMotion`, `computeRimData`, `attachGlissePress` (+2) | 6 | `src/shared/glisse_glass.ts` |
| `IS_PUBLIC_DIST`, `isPrivateServiceId`, `isPublicHiddenView`, `filterBallMenuForChannel`, `hasActiveBallMenuApp`, `formatBallQrTabLabel` (+7) | 4 | `src/shared/channel.ts` |
| `ORB_SKINS`, `ORB_USAGE_TIERS`, `normalizeOrbSize`, `formatOrbCompactTokens`, `computeOrbMeter`, `normalizeOrbSkin` (+5) | 3 | `src/ball/orb_canvas.ts` |
| `hideTooltip`, `positionTooltip`, `showHeatTooltip`, `showBarTooltip`, `showCandleTooltip`, `showAreaTooltip` | 3 | `src/dashboard/tooltips.ts` |
| `parseUnifiedDiffLines` | 3 | `src/shared/diff.ts` |
| `DEFAULT_APPEARANCE_CONFIG`, `DEFAULT_HOME_MODULE_PREFS`, `DEFAULT_MONITOR_CONFIG`, `TAURI_EVENTS` | 3 | `src/shared/ipc/types.ts` |
| `OPENDESIGN_DASHBOARD_URL`, `isSafeConsoleUrl`, `applyCustomPlanPreset`, `createEmptyCustomPlan`, `buildCustomPlanId`, `applyTestResultToDraft` (+1) | 2 | `src/panel/home_custom_plans.ts` |
| `disposeHomeTrendLite`, `renderHomeTrendLite` | 2 | `src/panel/home_trend_lite.ts` |
| `readyCloudEndpoint`, `isCloudEndpointPublic`, `WECHAT_MUSE_BRIDGE_PROMPT`, `evaluateWechatAwayReadiness`, `EXTRA_GATEWAY_PRESETS`, `mergeHubPresets` (+1) | 2 | `src/panel/hub_wizard.ts` |
| `initSubviewRouter` | 2 | `src/panel/subview_router.ts` |
| `WHATS_NEW_SEEN_KEY`, `openWhatsNewCard`, `syncUpdatePolicyUi`, `triggerManualUpdateCheck`, `disposeUpdaterUi`, `initUpdaterUi` | 2 | `src/panel/updater_ctrl.ts` |
| `installPrismPointerFx` | 2 | `src/shared/prism_fx.ts` |
| `SETTINGS_GROUPS`, `renderSettingsSections` | 1 | `src/panel/settings_schema.ts` |
| `readConnectionDiagnosticError`, `connectionDiagnosticFeedback`, `diagnoseWebQuotaConnection`, `delegateRetrySectionTitle`, `delegateCircuitNotice`, `delegateResetAcceptedMessage` (+1) | 1 | `src/shared/conn_diagnostic.ts` |
| `unquoteGitPath`, `extractDiffHeaderPath`, `parseDiffPatch`, `createDiffView` | 1 | `src/shared/diff_view.ts` |
| `isTauriRuntime`, `listenEvent`, `createEmptyMonitorSnapshot`, `createEmptyWebQuotaStatus`, `createEmptyDelegateOverview`, `ipc` (+7) | 1 | `src/shared/ipc/client.ts` |
| `askConfirm` | 1 | `src/shared/ipc/confirm.ts` |
| `extractErrorParts`, `formatIpcError`, `classifyActionableError` | 1 | `src/shared/ipc/errors.ts` |
| `tauriWin` | 1 | `src/shared/ipc/window.ts` |
| `instantMotion`, `settleActiveMotion`, `onMotionEnvironmentChange`, `animateSection`, `flipLayout`, `observeViewStageTransitions` | 1 | `src/shared/motion.ts` |
| `canonicalizeJson`, `signRemoteConfigObject`, `verifyRemoteConfigObject` | 0 | `scripts/sign_remote_config.d.mts` |
| `EN_DICT`, `EN_PATTERNS` | 0 | `src/shared/i18n/en.ts` |

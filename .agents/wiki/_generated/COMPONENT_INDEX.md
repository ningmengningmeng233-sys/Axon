# 组件、变体与可复用能力索引（自动生成）

> 解析引擎：`TypeScript Compiler AST v5.9.3` | 扫描源码文件数：`13`
> **防造轮子铁律**：新增组件或 Hook 前，必须先核对下表；优先通过新增 `variant / size / mode / slot` Props 扩展既有组件！

## 1. UI 组件与变体清单（共 0 个，按被复用频次排序）

_当前未检测到导出的前端组件。_

## 2. 自定义 Hooks 索引（共 0 处）

_当前未检测到导出的 `use*` Hooks。_

## 3. 高频共享模块与工具（共 4 处）

| 导出符号（前 6 项） | 引用次数 | 文件路径 |
| :--- | :---: | :--- |
| `DEFAULT_APPEARANCE_CONFIG`, `DEFAULT_HOME_MODULE_PREFS`, `DEFAULT_MONITOR_CONFIG`, `TAURI_EVENTS`, `isTauriRuntime`, `formatIpcError` (+5) | 8 | `src/shared/ipc.ts` |
| `USAGE_PERIOD_OPTIONS`, `getUsagePeriodLabel`, `finiteNumber`, `formatCompactValue`, `formatCompactTokens`, `formatExactTokens` (+22) | 4 | `src/shared/format.ts` |
| `parseUnifiedDiffLines` | 3 | `src/shared/diff.ts` |
| `THEME_PRESETS`, `isValidHex`, `normalizeHex`, `hexToRgbTriplet`, `isLightHex`, `resolveThemePreset` (+3) | 3 | `src/shared/themes.ts` |

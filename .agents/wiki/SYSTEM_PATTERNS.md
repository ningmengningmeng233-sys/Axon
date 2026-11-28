# 系统技术约定与复用模式（System Patterns）

> 本文件维护 `LingoBall-v2 × Token-Monitor` 二合一项目的架构惯例、状态流转与扩展规范，由 `wiki` 持续增量编译维护，严禁流水账。

## 1. 技术栈与目录分层职责

- **技术底座**：
  - 后端：Rust + Tauri v2 (`src-tauri/`)，管理 Windows 底层材质、全局快捷键、进程隔离、加密凭据、`tokscale` 监控聚合引擎与通道自动重连。
  - 前端：Vite 6 + TypeScript 5.8+（原生 ESM，零前端重量框架运行时），体积门禁严控在 300 KB (`dist < 307,200 bytes`)。
  - 核心共享层：`src/shared/`（所有多窗口共用的类型定义、IPC 封装、格式化工具、主题引擎、Diff 解析器）。
- **多窗口架构（5 大 Entry Points）**：
  1. `main` (`index.html` + `src/panel/`)：一屏整合流主面板，包含快捷桥接条、模块化用量流（拖拽排序/显隐）与设置页。
  2. `ball` (`ball.html` + `src/ball/`)：桌面悬浮灵珠（WebGL / Canvas 动画 + 边缘停靠），默认常驻。
  3. `approve` (`approve.html` + `src/approve/`)：安全审查与危险指令/写操作审批弹窗。
  4. `dashboard` (`dashboard.html` + `src/dashboard/`)：独立宽屏统计大盘（KPI 带、370 天发光热力图、堆叠柱状图 / K 线图、下钻明细与账单导出）。
  5. `edgeDock` (`edge-dock.html` + `src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠胶囊（默认关闭的可选组件）。

## 2. 状态流转与 IPC 请求约定

- **IPC 通信唯一收拢**：所有与后端的通信必须通过 `src/shared/ipc.ts` 导出的 `ipc` 对象与 `listenEvent`，严禁在业务组件中直接引入 `@tauri-apps/api/core` 的裸 `invoke`。
- **配置持久化与向下兼容**：
  - 后端 `AppConfig` 的所有新增字段必须标记 `#[serde(default = "...")]`，确保旧版本 `config.json` 能够无损平滑升级。
  - 窗口尺寸与位置变动使用 500ms 节流防抖调用 `persist_config()`，并在关闭或隐藏时强刷落盘。
- **实时事件规范（`TAURI_EVENTS`）**：
  - `lingoball://appearance-updated`：外观参数（透明度、预设、模糊度、壁纸）全窗广播更新。
  - `lingoball://monitor-updated`：用量快照与额度刷新事件广播。
  - `lingoball://dashboard-tab`：多窗口联动直接定位到统计大盘指定 Tab。
  - `workspace://changed`：载荷为 `string` 类型的 `workspace_id`（十六进制摘要），前端通过 `resolveWorkspaceLabel` 转换为人类可读名称。

## 3. UI 规范与视觉体系

- **磨砂与三态窗口（Windows Glass）**：
  - 支持 `topmost`（置顶）、`normal`（普通）、`desktop`（贴桌面壁纸）三态切换。
  - 局部透明悬浮挂件（如 `ball`、`edge-dock`）休眠时必须收缩物理 HWND 尺寸，禁止对全窗调用亚克力磨砂，防止吞噬桌面点击事件。
- **主题与样式扩展（`src/shared/themes.ts`）**：
  - 基于 CSS 变量（`--glass-bg`, `--glass-blur`, `--accent-color`, `--text-primary` 等）。
  - 内置 `smoked-glass`（烟熏玻璃）、`cyberpunk` 等预设，支持一键切换汇率符号（`¥` / `$`）与平滑 UI 缩放（70%~160%）。
- **极端态与四态保证**：
  - 所有展示长文本、路径、模型名的区域必须应用 `.truncate-ellipsis` 并配置原生 `title` 或自定义 Tooltip。
  - 必须完整处理 `Loading`、`Empty`（引导导入/扫描）、`Offline / Degraded`（保留旧缓存并带离线标签）、`Normal` 四态。

## 4. 增量开发红线（Never Violate）

1. **类型零容忍**：全仓严禁使用 `any`、`@ts-ignore`、裸 `as` 强转；若涉及 Node 原生环境单测，必须在 `src/shared/node-builtins.d.ts` 提供零 `any` 的环境声明。
2. **零留白与未完成代码**：严禁提交包含 `TODO`、`FIXME`、`unimplemented!()` 或 `todo!()` 的代码进仓库。
3. **体积与安全红线**：严禁将二进制文件（如 `tokscale.exe`）提交进 git；严禁明文存储凭据，所有敏感 Token 必须走 DPAPI / `secrets.enc` 加密。

# 项目架构与知识图谱总索引（Wiki Index）

> 本目录由 **Swarm Forge** 维护：`_generated/` 为 AST 脚本确定性提取，其余文档为迭代过程中持续增量编译的语义词条。

## 1. 结构与复用必查索引
- [组件变体与 Hooks 清单](./_generated/COMPONENT_INDEX.md) — **新建任何组件/Hook 前必查**
- [模块依赖图谱与爆炸半径](./_generated/MODULE_GRAPH.md) — **跨模块改动与定位实现必查**
- [交互式可视化架构看板](./_generated/graph-viewer.html) — **面向人类：浏览器直接打开查看 L1 模块拓扑 / L2 爆炸半径 / L3 组件变体库**
- [系统技术约定与设计模式](./SYSTEM_PATTERNS.md) — 状态管理、接口请求、样式与多窗口架构规范
- [高频踩坑与错题本](./PITFALLS.md) — **编码与 Review 前必读，防止重犯历史扣分项（当前已沉淀 5 条铁律）**

## 2. 核心架构与业务域速览
- **多窗口架构 (Multi-Window)**：
  - `main` (`src/panel/`)：一屏整合流主面板，包含快捷桥接条、模块化用量流（拖拽排序/显隐）与设置页。
  - `ball` (`src/ball/`)：WebGL 灵动悬浮球，支持 6 款灵珠着色器与边缘磁吸。
  - `approve` (`src/approve/`)：安全控制审批窗口，支持 Diff 查看与一键审批/拒绝。
  - `dashboard` (`src/dashboard/`)：独立宽屏统计大盘，包含 370 天发光热力图、趋势堆叠柱状图/K 线图、下钻明细与多格式账单导出。
  - `edgeDock` (`src/edge-dock/`)：桌面边缘隐形/悬停半透明停靠条（默认关闭）。
- **共享底座 (`src/shared/`)**：
  - `ipc.ts`：唯一合法 IPC 请求门面、事件监听与完整类型定义。
  - `format.ts`：Token/金额/时间/汇率格式化、拖拽排序与列表过滤算法。
  - `themes.ts`：磨砂玻璃材质、主题预设、色彩计算与 DOM 变量注入。
  - `diff.ts`：统一 Diff 格式行解析与高亮引擎。
- **后端引擎 (`src-tauri/`)**：
  - `monitor/`：`tokscale` 桥接、套餐额度探测与用量聚合。
  - `platform/win.rs`：Windows 亚克力磨砂、三态窗口与边界记忆。
  - `tunnel/`：反向隧道（ngrok / Tailscale / Cloudflare）自动重连与健康诊断。

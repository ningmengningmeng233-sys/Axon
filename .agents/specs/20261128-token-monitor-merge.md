# 需求验收契约：灵桥小球 × Token-Monitor 二合一升级

## 1. 产品定位与核心目标
将 `LingoBall-v2`（安全 MCP 本地工作区桥接 + WebGL 悬浮灵珠）与 `Token-Monitor`（MIT 开源全机 AI 用量 & 套餐额度监控）深度二合一，赋予常驻桌面刚需，可完全独立运行并直接替代原版 `Token Monitor`。

## 2. 核心功能与交互契约
- **一屏整合流主面板（复用 `Token-Monitor` 视觉与布局系统）**：
  - 顶部常驻精简「桥接条」：一键看清/切换通道状态（ngrok / Tailscale / 直连）、当前工作区、一键复制连接配置、免审/审批模式速切、待审批提醒徽标。
  - 下方模块流直接吸收 `Token-Monitor` 卡片结构：周期切换（今日 / 本周 / 近 7 天 / 本月 / 近 30 天 / 全部）、大号总消耗与人民币/美元费用（默认人民币 `¥`，一键切 `$` + 汇率同步）、套餐剩余额度与重置倒计时、本机各 AI 工具与本地模型拆解、22 周/全年发光热力图。
  - 支持首页模块自由勾选显隐 + 垂直拖拽排序，设置页改造为带搜索过滤的折叠手风琴分组。
- **独立宽屏「统计大盘（Dashboard）」窗口（复用 `usageCharts.js` + `dashboard.js/css`）**：
  - 顶部 KPI 指标带、370 天聚光灯热力图、Trends 趋势页（7d / 30d / 90d / 1y / 全部，堆叠柱状图 & K 线图切换）、按工具/模型/项目/会话下钻明细，支持一键导出 CSV / JSON / HTML 账单报告。
- **全机 AI 监控内核 + 首次一键导入**：
  - 独立内置全机扫描（通过 `tokscale` + 本地模型/自同步扫描器覆盖 Claude Code、Codex、Antigravity、Cursor、Cherry Studio、Ollama、OpenCode、Qoder、Muse、MiMo 等 40+ AI 与本地模型）+ 主流 AI 套餐剩余额度拉取（含倒计时与燃烧速率），并叠加灵桥自身 MCP 桥接统计。
  - 检测到本机 `%APPDATA%\Token Monitor` 存在旧数据时，顶部出现非阻塞引导条支持一键导入历史用量、设置与已配置凭据（不污染源码与发布包）。
- **窗口手感与桌面形态（保留灵珠为主入口）**：
  - 保留 6 款 WebGL 悬浮灵珠 + 仅重要告警/审批弹胶囊；主面板标题栏新增三态行为按钮（悬浮置顶 / 普通窗口 / 贴桌面壁纸）、支持任意拉伸（窄小窗口自动切换极简卡片态）、自定义全局呼出快捷键、玻璃透明/模糊/缩放滑块 + Windows 失焦通透材质 + 多套主题预设与背景图。
  - 屏幕侧边隐形停靠条（Edge Dock）作为设置中**默认关闭**的可选开关。
- **桥接痛点根治**：
  - 启动自动恢复上次启用通道 + 掉线指数退避自动重连；
  - 活动与撤回按任务/时间段自动分组为会话，展开可见每步工具调用、消耗与文件 Diff，支持单步或整段一键撤回。
- **显式砍掉（防臃肿）**：不做 Cloudflare 多设备云端 Hub 同步、iCloud 同步、Discord RPC、外挂插件商店。

## 3. 四态预期
- **加载态**：首扫或刷新额度时展示骨架/局部微动微标，不阻塞桥接开关与历史缓存渲染。
- **空数据态**：未检测到本机 AI 记录或尚未配置某家额度时，显示清晰引导与一键扫描/导入按钮，不报白屏或零散报错。
- **异常/断网态**：通道掉线显示自动重连倒计时；额度接口或汇率失败保留上次缓存并标注“离线缓存”，不中断本地用量扫描。
- **极端态**：长模型名/文件路径/超宽数字自动省略号+完整 Tooltip；窗口缩至最小（≥240×140）平滑切换极简卡片无裁切溢出。

## 4. 复用资产与改动面
- **直接吸收复用（`F:\AI\Token-Monitor\source\`, MIT）**：`usageCharts.js`、`themePresets.js`、`styles.css`（玻璃变量/热力图/手风琴/紧凑卡）、`dashboard.js/css`、`fixedPeriodRanges.js`、`homeModulePreferences.js`、`verticalDragSort.js`、`compactTokens.js`/`compactMoney.js`/`currency.js`、`clientCatalog.js`、`limits/` 架构与 `tokscale` 扫描引擎。
- **扩展现有 `LingoBall-v2` 模块**：`src-tauri/src/`（`config.rs`、`platform/win.rs`、`tunnel/mod.rs`、`token_stats.rs`、新增 `monitor/` 引擎与 `edge_dock`）、`src/panel/`、`src/shared/ipc.ts`、新增 `dashboard.html` & `src/dashboard/`、`edge-dock.html` & `src/edge-dock/`。

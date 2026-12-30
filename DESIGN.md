# 智枢（Axon）v2.5.0 UI 升级设计契约（DESIGN.md）

> 主力技能：`de-ai-ui` + `impeccable`（克制、工具质感、严禁塑料紫蓝渐变与大面积 `backdrop-filter: blur()`），复用 `rein1t/agy-agent-team`（MIT）纯零框架 TypeScript/CSS 组件并统一映射智枢既有 CSS Design Tokens。

## 1. 视觉 Token 与克制原则
- 沿用现有 `src/shared/themes.ts` 与 `src/panel/panel.css` / `src/approve/approve.css` 语义变量（`--bg`、`--card`、`--border`、`--text`、`--muted`、`--accent`、`--ok`、`--warn`、`--err`），同时保证深浅两套主题对比度清晰可读。
- 严禁新增外网字体、严禁大面积模糊层、严禁花哨发光霓虹边框、严禁破坏 `#btn-full-auto` 次级玻璃态（Pitfall #8）与 R7 凭据表单保焦点（Pitfall #18）。

## 2. 本次 UI 升级三块界面与四态契约
1. **审批窗口 & 后悔药 Diff 视图**（复用适配 `agy-agent-team` `diff-view.ts` / `diff-view.css`）：
   - 分文件折叠头、增删统计芯片（`+N / -M`）、左/右行号槽、增删行淡色语义底色；
   - 必须保留原有 Unicode `Cc/Cf/Zl/Zp` 控制与双向格式字符高亮安全警告（严守 `approve.test.ts`）。
   - 四态：`Normal`（渲染可折叠多文件 Diff）/ `Empty`（无变更展示安静占位提示）/ `Error`（解析异常回退纯文本安全展示）/ `Loading`（加载骨架行）。
2. **网页额度页：人话连通诊断 + 异步打工子代理任务卡**（复用适配 `connection-diagnostic.ts` / `retry-copy.ts`）：
   - 排障卡片将常见连接故障收敛为「当前卡点 + 1 个主修复动作」，取代长篇技术报错堆砌；
   - 异步打工子代理卡展示：当前运行中任务数、熔断保护状态（3 连败提示与一键恢复）、最近任务列表（标题、模型、状态胶囊 `运行中/已完成/部分完成/失败/已取消`、耗时、结果预览与取消按钮）；
   - 四态齐全：`Loading`（骨架行）/ `Empty`（说明如何在 IDE 通过 `gemini_dispatch` 后台派活）/ `Error`（熔断或读取失败提示 + 重试）/ `Normal`（实时任务列表）。
3. **面板丝滑过渡动效**（复用适配 `interaction-motion.ts` / `shared-transition.ts`）：
   - 视图切换仅做 160ms–200ms 轻位移与透明度过渡；系统开启 `prefers-reduced-motion: reduce` 时自动切换零动画直出。

## 3. 截图与验收门禁
- 前端必须满足：`tsc --noEmit` 0 错、`npm test` 全绿（含 `i18n_parity.test.ts` 零遗漏中文）、公开核心体积 `<= 1,200 KiB`、英文包 `<= 180 KiB`。
- 终审前必须对升级后的审批窗口 Diff 与主面板网页额度/异步子代理卡片产出真实渲染截图供 `reviewer` 视觉核验后方可签发 `APPROVED:`。

# 模块依赖拓扑与核心枢纽图谱（自动生成）

## 1. 顶层模块依赖图（Top 8 跨模块引用边）

```mermaid
flowchart LR
  M1["src/panel"] -->|84| M2["src/shared"]
  M3["src/dashboard"] -->|51| M2["src/shared"]
  M4["src/ball-menu"] -->|7| M2["src/shared"]
  M5["src/approve"] -->|6| M2["src/shared"]
  M6["src/edge-dock"] -->|6| M2["src/shared"]
  M7["src/ball"] -->|4| M2["src/shared"]
  M4["src/ball-menu"] -->|1| M7["src/ball"]
  M1["src/panel"] -->|1| M7["src/ball"]
```

## 2. 目录模块规模速览

| 模块目录 | 源码文件数 | 组件数 | Hooks 数 |
| :--- | :---: | :---: | :---: |
| `src/panel` | 24 | 0 | 0 |
| `src/shared` | 23 | 0 | 0 |
| `src/dashboard` | 12 | 0 | 0 |
| `src/ball` | 2 | 0 | 0 |
| `scripts` | 1 | 0 | 0 |
| `src/approve` | 1 | 0 | 0 |
| `src/ball-menu` | 1 | 0 | 0 |
| `src/edge-dock` | 1 | 0 | 0 |
| `root` | 1 | 0 | 0 |

## 3. 核心底座枢纽（Top Fan-In 被依赖最多的文件，修改需警惕爆炸半径）

| 被依赖文件 | 被引用次数 | 示例调用方（前 3 个） |
| :--- | :---: | :--- |
| `src/shared/ipc.ts` | 42 | `src/approve/main.ts`, `src/ball-menu/main.ts`, `src/ball/main.ts` … |
| `src/shared/format.ts` | 37 | `src/ball/main.ts`, `src/dashboard/bridge_fp_view.ts`, `src/dashboard/charts.ts` … |
| `src/panel/ctx.ts` | 14 | `src/panel/appearance_ctrl.ts`, `src/panel/bridge_ctrl.ts`, `src/panel/home_cards.ts` … |
| `src/shared/icons.ts` | 12 | `src/ball-menu/main.ts`, `src/dashboard/bridge_fp_view.ts`, `src/dashboard/ctx.ts` … |
| `src/shared/ui_moments.ts` | 12 | `src/dashboard/bridge_fp_view.ts`, `src/dashboard/fingerprint_view.ts`, `src/dashboard/main.ts` … |
| `src/shared/analytics.ts` | 12 | `src/dashboard/charts.ts`, `src/dashboard/clients_projects_view.ts`, `src/dashboard/ctx.ts` … |
| `src/shared/i18n/index.ts` | 8 | `src/approve/main.ts`, `src/ball-menu/main.ts`, `src/ball/main.ts` … |
| `src/shared/themes.ts` | 8 | `src/approve/main.ts`, `src/ball-menu/main.ts`, `src/dashboard/ctx.ts` … |
| `src/dashboard/charts.ts` | 8 | `src/dashboard/bridge_fp_view.ts`, `src/dashboard/clients_projects_view.ts`, `src/dashboard/ctx.ts` … |
| `src/shared/brand_icons.ts` | 8 | `src/dashboard/clients_projects_view.ts`, `src/dashboard/fingerprint_view.ts`, `src/dashboard/overview_view.ts` … |
| `src/panel/logic.ts` | 8 | `src/panel/appearance_ctrl.ts`, `src/panel/bridge_ctrl.ts`, `src/panel/ctx.ts` … |
| `src/shared/chart_core.ts` | 7 | `src/dashboard/charts.ts`, `src/dashboard/fingerprint_view.ts`, `src/dashboard/trends_view.ts` … |
| `src/shared/brand_guard.ts` | 6 | `src/approve/main.ts`, `src/ball-menu/main.ts`, `src/ball/main.ts` … |
| `src/shared/glisse_glass.ts` | 6 | `src/approve/main.ts`, `src/ball-menu/main.ts`, `src/dashboard/main.ts` … |
| `src/dashboard/ctx.ts` | 6 | `src/dashboard/clients_projects_view.ts`, `src/dashboard/main.ts`, `src/dashboard/overview_view.ts` … |
| `src/shared/channel.ts` | 4 | `src/ball-menu/main.ts`, `src/panel/hub_wizard.ts`, `src/panel/subview_router.ts` … |
| `src/ball/orb_canvas.ts` | 3 | `src/ball-menu/main.ts`, `src/ball/main.ts`, `src/panel/appearance_ctrl.ts` |
| `src/dashboard/tooltips.ts` | 3 | `src/dashboard/main.ts`, `src/dashboard/overview_view.ts`, `src/dashboard/trends_view.ts` |
| `src/shared/diff.ts` | 3 | `src/dashboard/sessions_view.ts`, `src/panel/logic.ts`, `src/shared/diff_view.ts` |
| `src/shared/ipc/types.ts` | 3 | `src/shared/channel.ts`, `src/shared/ipc.ts`, `src/shared/ipc/client.ts` |
| `src/shared/prism_fx.ts` | 2 | `src/dashboard/main.ts`, `src/panel/appearance_ctrl.ts` |
| `src/panel/home_trend_lite.ts` | 2 | `src/panel/analytics_views.ts`, `src/panel/home_cards.ts` |
| `src/panel/subview_router.ts` | 2 | `src/panel/ctx.ts`, `src/panel/main.ts` |
| `src/panel/hub_wizard.ts` | 2 | `src/panel/ctx.ts`, `src/panel/subview_router.ts` |
| `src/panel/home_custom_plans.ts` | 2 | `src/panel/home_cards.ts`, `src/panel/home_cards_limits.ts` |

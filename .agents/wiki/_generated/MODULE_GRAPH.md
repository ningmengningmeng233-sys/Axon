# 模块依赖拓扑与核心枢纽图谱（自动生成）

## 1. 顶层模块依赖图（Top 5 跨模块引用边）

```mermaid
flowchart LR
  M1["src/panel"] -->|6| M2["src/shared"]
  M3["src/dashboard"] -->|4| M2["src/shared"]
  M4["src/edge-dock"] -->|3| M2["src/shared"]
  M5["src/approve"] -->|2| M2["src/shared"]
  M6["src/ball"] -->|1| M2["src/shared"]
```

## 2. 目录模块规模速览

| 模块目录 | 源码文件数 | 组件数 | Hooks 数 |
| :--- | :---: | :---: | :---: |
| `src/shared` | 4 | 0 | 0 |
| `src/ball` | 2 | 0 | 0 |
| `src/dashboard` | 2 | 0 | 0 |
| `src/panel` | 2 | 0 | 0 |
| `src/approve` | 1 | 0 | 0 |
| `src/edge-dock` | 1 | 0 | 0 |
| `root` | 1 | 0 | 0 |

## 3. 核心底座枢纽（Top Fan-In 被依赖最多的文件，修改需警惕爆炸半径）

| 被依赖文件 | 被引用次数 | 示例调用方（前 3 个） |
| :--- | :---: | :--- |
| `src/shared/ipc.ts` | 8 | `src/approve/main.ts`, `src/ball/main.ts`, `src/dashboard/main.ts` … |
| `src/shared/format.ts` | 4 | `src/dashboard/main.ts`, `src/edge-dock/main.ts`, `src/panel/logic.ts` … |
| `src/shared/diff.ts` | 3 | `src/approve/main.ts`, `src/dashboard/main.ts`, `src/panel/logic.ts` |
| `src/shared/themes.ts` | 3 | `src/dashboard/main.ts`, `src/edge-dock/main.ts`, `src/panel/main.ts` |
| `src/ball/orb_canvas.ts` | 1 | `src/ball/main.ts` |
| `src/ball/main.ts` | 1 | `src/ball/orb_canvas.ts` |
| `src/dashboard/charts.ts` | 1 | `src/dashboard/main.ts` |
| `src/panel/logic.ts` | 1 | `src/panel/main.ts` |

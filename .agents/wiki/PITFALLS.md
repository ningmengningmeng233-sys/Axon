# 项目高频踩坑与错题本（Pitfalls & Guardrails）

> 本文件记录历次 `strict-review` 打回暴露出的真实项目易错点（原位去重合并，严控在 30 条以内，不记日期流水账）。所有 Author 动工前必读：

1. **[Tauri/Windows] 局部透明置顶窗禁刷全窗亚克力 & 必须物理缩窗**：
   - 禁止：类似 `ball` / `edge-dock` 这类局部置顶挂件对整个 HWND 调用 `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`（会产生全屏/大矩形幽灵透明底板吞噬鼠标事件）。
   - 必须：休眠态必须收缩物理窗口尺寸（如收起至 `32×224`），仅悬停展开时才扩至 `300×440`（展开先移位后扩窗、收起先缩窗后移位），避免透明置顶区吞噬桌面侧边滚动条点击。

2. **[Tauri/IPC] 事件载荷与工作区 ID 展示规范**：
   - 禁止：前端将 `workspace://changed` 事件载荷当作对象解构，或直接向用户呈现 16 位 hex 的 SHA-256 `workspace_id`。
   - 必须：明确 `workspace://changed` 载荷仅为 `string` 类型的 `workspace_id`；展示时必须通过 `resolveWorkspaceLabel` 结合 `config.active_workspace` 与 `recent_workspaces` 映射为人类可读的工作区目录名。

3. **[Tauri/Window] 多窗口配置变更必须同步更新冒烟契约与窗口记忆**：
   - 禁止：仅修改 `tauri.conf.json` 的窗口列表或最小尺寸，漏掉 Rust 端集成测试契约。
   - 必须：增删改窗口属性时同步更新 `src-tauri/tests/skeleton_smoke.rs`；可拉伸窗口接入 `Moved`/`Resized` 500ms 节流持久化 `panel_bounds`，呼出时优先恢复并钳制在显示器工作区内，避免无条件重置。

4. **[Rust/Build] Windows 大规模集成测试并发链接防页面文件溢出**：
   - 禁止：在 Windows 环境无约束并发链接 12+ 个大型 Tauri 集成测试二进制导致触发 `os error 1455`（页面文件不足）。
   - 必须：运行全量集成测试时显式追加 `-j 1` 或 `-j 2`（如 `cargo test -j 1 --manifest-path src-tauri/Cargo.toml`）限制并发链接消耗。

5. **[TypeScript] 无 Node 类型环境下内置模块单测类型声明规范**：
   - 禁止：为了绕过 `node:test` / `node:assert/strict` 缺少 `@types/node` 而引入 `any` 或 `@ts-ignore`。
   - 必须：在 `src/shared/node-builtins.d.ts` 提供精确的最小化声明，保证全仓 `npx tsc --noEmit` 零报错、零 `any`、零忽略。

# P2-01 实验评估报告：手动查额度契约实验（`docs/fusion/quota-decision.md`）

> **工单归属**：`P2-01`（独立隔离实验，生产构建 `dist/` 增量 **`0 B`**）
> **对照参考**：`Claude-Cage`（只读对照 `internal/workbench/claude_accounts_http.go`、`claude_accounts.go`、`claude_accounts_usage.go`）
> **实验文件**：`experiments/fusion/quota/fixtures.json`、`experiments/fusion/quota/contract.test.mjs`

---

## 1. 实验目的与核心验证范围

本实验在零生产代码耦合、零真实凭证读取、零真实网络请求的完全隔离沙箱下，验证若智枢后续评估引入类似 `Claude-Cage` `claude-accounts.get` 的“手动查账号额度”只读入口时，必须满足的 8 项安全与数据口径契约：

1. **调用前显式风险提示**：触发前必须明确提示「显示的可能是旧记录，原应用随后可能联网更新」，未经用户确认禁止放行。
2. **单次手动触发（零后台轮询）**：禁止 `setInterval` 或后台自动轮询；被动读取与面板未触发时上游探测次数恒为 `0`。
3. **`pollClaudeAccounts` 候选账号 1 分钟节流**：按候选账号各自 `attempted[id]` 记录 60 秒（`60,000 ms`）节流冷却；跳过 `source == "default"`、`code_unlinked == true`、`enabled == false`、已在 `usageActive`/`refreshing` 或 `panelRunning == true` 状态下的账号；每次仅派发 1 个最久未检查账号（含空闲的 `PendingLogin`）。
4. **异步更新与初次返回分离**：严格复现 `listClaudeAccounts` 的“先 `jsonReply(view)` 返回缓存快照，再异步执行 `pollClaudeAccounts(list)`”两阶段行为，确保初次调用不被上游探针阻塞，且探针异常不破坏初次缓存。
5. **无数据 (`null`) 与真零 (`0`) 严格分离**：`used_percentage === 0` 表示真实 `0%` 已用（`remaining = 100%`）；`quota === null`、`five_hour === null` 或 `used_percentage === null` 保持 `unknown` / `null`，绝不强转为 `0`。
6. **严禁跨周期相加**：5 小时窗口（`five_hour`）与 7 天窗口（`seven_day`）必须分别展示；若计算综合可用余量，仅取各未过期有效窗口中的木桶短板最小值（`min`），严禁将 `5h + 7d` 相加或把已过期窗口混入计算。
7. **未授权 / 锁定 / 离线回退合成占位数据**：当授权失效、原应用锁定或未就绪时，回退到脱敏合成占位视图，探测次数保持 `0`。
8. **零读取真实凭证**：实验夹具（`fixtures.json`）仅含 `*.invalid` 合成占位账号，零真实邮箱、Token、Cookie、API Key 或个人 OS 路径。

---

## 2. 自动化契约验证结果

- 执行命令：`node --test experiments/fusion/quota/contract.test.mjs`
- 验证规模：**24 / 24 用例全部通过**（覆盖 59,999ms vs 60,000ms 节流边界、异步先后分离、`null` vs `0`、跨周期禁止相加、`mergeQuota` 时间戳防回退与脏数据拦截、未授权回退及静态零凭据扫描）。

---

## 3. 正式立项评估结论与建议

### 评估结论：**当前 v2.2.0 建议暂缓正式立项（Hold / 保持仅实验态）**

**核心依据如下**：

1. **只读边界与隐式联网张力**：对照 `Claude-Cage` 实仓 `claude_accounts_http.go:59-60` 证实，`GET /api/claude-accounts`（即 `claude-accounts.get`）在返回缓存 `view` 后会**顺带调用 `s.pollClaudeAccounts(list)`**，在满足 1 分钟节流条件时异步触发一次上游额度刷新。这与智枢 P1 阶段“手动只读探活、绝不隐式触发原应用对外联网/写状态”的保守策略存在行为张力；即便在调用前给出提示，普通用户仍容易将其误解为纯本地只读查看。
2. **隐私与脱敏面显著扩大**：`claude-accounts.get` 返回体包含账号 `email`、`organization`、`plan`、登录异常提示与账号列表，若正式接入智枢，必须增加额外的账号匿名化映射、错误原文过滤与多账号 UI 状态机维护成本。
3. **功能重叠与体积预算约束**：智枢 v2.2.0 已通过 `B03/B04` 覆盖本机 5h 滚动用量、网关负载与 12 项体检，并通过 `P1-01/02` 覆盖 Windows 下对 Cage 状态（`environment` / `network`）的窄接口只读查看。目前轻量版 ZIP 硬上限为 `5 MiB`（`5,242,880 B`），为收益有限的跨应用账号列表再新增正式命令与 UI 会挤占核心功能预算。

### 后续重新评估条件（Trigger for Re-evaluation）

仅当满足以下全部条件时，才建议在后续版本（如 v2.3+）重新评估正式立项：
1. 上游 `Claude-Cage` 提供不触发 `pollClaudeAccounts` 的纯本地缓存只读端点（或显式 `poll=false` 参数）；
2. 智枢侧完成全量邮箱/组织名匿名哈希与脱敏契约审校；
3. 发行包体积预算具备充足余量且用户明确需要多 Claude 账号剩余百分比聚合展示。

# 客户端配置目标规范（`docs/fusion/client-targets.md`）

> 本文档已严格脱敏，不包含任何本机用户名、个人绝对路径、API Key、Token 或账号邮箱。所有路径均采用系统环境变量/标准模板表示。

---

## 1. 目标客户端与路径模板

对齐 `src-tauri/src/webquota/connect.rs:202-242` 与实机只读取证，宿主管理两类客户端目录：

| `ClientTargetId` | 客户端名称 | Windows 路径模板 | macOS 路径模板 | Linux 路径模板 |
|---|---|---|---|---|
| `lab` | AGY Lab | `%APPDATA%\AGY Lab\` | `~/Library/Application Support/AGY Lab/` | `$XDG_CONFIG_HOME/AGY Lab/`（回退 `~/.config/AGY Lab/`） |
| `original` | Antigravity | `%APPDATA%\Antigravity\` | `~/Library/Application Support/Antigravity/` | `$XDG_CONFIG_HOME/Antigravity/`（回退 `~/.config/Antigravity/`） |

每个目标目录下需纳入事务管理的核心配置文件：

1. **`model-connections.json`**：外部自定义模型连接数组（JSON Array）。
2. **`native-model-slots.json`**：客户端模型选择器对应的槽位编号映射（JSON Object）。
3. **客户端并发控制提示**：部分客户端目录下可能存在 `lockfile`（只读观察，不破坏客户端自身锁）；写入前必须由宿主持有 `<state>/fusion/v1/locks/profile-<targetId>.lock` 与 `file-<key>.lock`。

---

## 2. 编码、BOM、注释与换行符规范

实机只读采样（`%APPDATA%\AGY Lab\`）与 B01 适配器保真要求如下：

| 属性 | `model-connections.json` 实机特征 | `native-model-slots.json` 实机特征 | B01 适配器强制规则 |
|---|---|---|---|
| 字符编码 | UTF-8（无 BOM） | UTF-8（无 BOM） | 读取时检测前导 `0xEF 0xBB 0xBF`（UTF-8 BOM）；若原文件含 BOM，写回时**必须保留** BOM；严禁静默转码。 |
| 换行符 | Windows 为 CRLF（`\r\n`，实测 26 处 CRLF / 0 LF） | 单行紧凑 JSON（0 CRLF / 0 LF） | 探测原文件主换行符（`\r\n` vs `\n` vs 单行紧凑）及末尾换行，尽量按原格式风格写回。 |
| JSONC 注释 | 实机无注释 | 实机无注释 | 解析前检查是否含 `//` 行注释或 `/* ... */` 块注释；若存在 JSONC 注释，优先通过结构化无损边界处理，无法安全保留注释时禁止静默丢弃，返回 `DRIFT` / `CONFLICT` 供用户预览确认。 |
| 未知字段 | 含可选扩展字段（如 `displayName` 等） | 含 `officialSlots` 数组及各类 `agy-ext-*` 键 | **全量保留**非宿主管理的条目及其全部未知字段与数组相对顺序。 |
| 原子替换 | 原 `connect.rs` 仅用 `atomic_write_bytes` | 原 `connect.rs` **完全未关联** | B01 在 Windows 上替换已存在目标文件必须使用同卷 `ReplaceFileW`（新文件场景用同卷原子创建）；macOS 使用同卷临时文件 + `fsync` + `rename` + 目录 `fsync`。 |

### 历史元数据迁移约定
- 现行 `connect.rs` 在客户端目录旁写入 `*.bak-lingohub-*` 与 `model-connections.json.lingohub-meta.json`。
- B01 接管后，新快照、事务日志与所有权账本统一迁入宿主私有目录 `<state>/fusion/v1/{owners,tx,locks}`，**不再向客户端配置目录追加新的伴随备份或元数据文件**；同时对既有 `.lingohub-meta.json` 与 `*.bak-lingohub-*` 保持只读兼容识别以支持 `RepairLegacy`。

---

## 3. 条目结构与槽位关联链（`shortId12` 折叠机制）

### 3.1 `model-connections.json` 条目格式
宿主 `connect.rs` 写入的受管条目结构：
```json
{
  "id": "lingohub-webquota-gemini-4-neon",
  "baseUrl": "http://127.0.0.1:18084/v1",
  "model": "gemini-4-neon",
  "apiKey": "<local-relay-key>",
  "contextTokens": 1000000,
  "providerContextTokens": 1000000,
  "supportsImages": true
}
```
注：外部独立版手动/脚本配置的条目通常使用标准 UUID 作为 `id`（例如 `6d04458f-6ee3-4e73-ac07-86f797c6c333`），`baseUrl` 常指向 `http://127.0.0.1:8084/v1`，且可能省略 `apiKey`（由 `8084` 中转补头）。

### 3.2 `native-model-slots.json` 键命名规则与 **24 条历史孤儿键**成因
通过只读核查实机 `AGY Lab\native-model-slots.json` 与历史清洗备份 `native-model-slots.json.bak-20261216-clean`，确认客户端槽位键派生规则为：

1. **短 ID 派生（`<shortId12>`）**：客户端取 `model-connections.json` 中每条记录的 `id`，去除 `-` 等非字母数字分隔符后取前 **12** 个字符：
   - 外部 UUID `6d04458f-6ee3-4e73-ac07-86f797c6c333` → `6d04458f6ee3`
   - 智枢旧/现行前缀 `lingohub-webquota-<model>`（或历史原型 `lingohubwebq...`）→ 去掉 `-` 后变成 `lingohubwebquota...`，前 12 个字符全部折叠为 **`lingohubwebq`**！
2. **每组 `<shortId12>` 最多派生 4 × 6 = 24 个槽位键**：
   - **4 组前缀**：
     1. `agy-ext-<shortId12>`
     2. `agy-ext--exec-<shortId12>`
     3. `agy-ext--exec-<shortId12>...--window0`
     4. `agy-ext--exec-<shortId12>...--window1`
   - **6 种 reasoning effort 后缀**（插在 `<shortId12>` 之后、`--windowN` 之前）：
     `-low`、`-medium`、`-high`、`-minimal`、`-xhigh`、``（无后缀基础槽）
   - 实机历史备份 `native-model-slots.json.bak-20261216-clean` 中实测存在精确 **24** 条 `lingohubwebq` 孤儿键（槽位编号 `1255` ~ `1278`），而清洗后的 `native-model-slots.json` 保留了有效外部连接与其它既有键（共 55 个槽位键 + `officialSlots: []`）。

---

## 4. 孤儿判定规则与防误删红线

**核心红线（B01 强制执行）：严禁仅凭键名包含 `lingohubwebq` 或计数 `== 24` 直接判定为孤儿并删除！**

判定某个 `<shortId12>` 对应的槽位键是否属于可清理孤儿，必须同时满足全部证据链：
1. **活跃引用检查**：遍历当前 `model-connections.json` 中**所有保留条目**（包括用户自建条目、外部独立版条目、以及同前缀用户自建条目如 `lingohubwebq-user-custom`），按客户端同款 `shortId12(id)` 规则计算活跃 `<shortId12>` 集合。只要任一保留条目映射到该 `<shortId12>`，则该 `<shortId12>` **禁止删除**。
2. **宿主归属/历史证据检查**：当 `<shortId12>` 不在活跃保留集合中时，仍需命中以下证据之一才允许纳入 `RepairLegacy`（`H0 -> H1`）清理范围：
   - 宿主 `<state>/fusion/v1/owners/<targetId>.json` 或兼容读取的历史 `.lingohub-meta.json` / `*.bak-lingohub-*` 中曾记录过映射到该 `<shortId12>` 的历史 `lingohub-webquota-*`（或已登记历史 `lingohubwebq*`）连接；
   - 未命中归属证据的第三方未知键（例如其它插件留下的历史 UUID 短键 `175a339f7a51` 等），默认按外部未知状态保留或仅在用户显式预览确认后处理，**绝不静默删错**。
3. **清洁基准 `H1`**：`RepairLegacy` 将 `H0` 清洗为干净基准 `H1` 并落盘快照；此后一切正常接入/更新（`H1 -> H2..Hn`）默认撤回目标均为 **`H1`**，严禁把 `H0` 时代的孤儿污染重新带回。

---

## 5. 脱敏测试夹具规范（供 `B01` 单测复用）

在 B01 的隔离临时目录测试中，必须构造同时包含以下 3 类键的脱敏夹具样本（禁止使用真实密钥/UUID）：

1. **`model-connections.json`（初始 H0）**：
   - 外部有效键（例如 `id: "ext-aa11bb22-cc33-4444-8888-000000000001"`、`baseUrl: "http://127.0.0.1:8084/v1"`、`model: "gemini-4-neon"`）→ `shortId12 = "extaa11bb22c"`（注：若测标准 UUID 风格，可用 `"11112222-3333-4444-5555-666677778888"` → `"111122223333"`）
   - 混合用户同前缀键（当测试“混合碰撞保护”场景时）：`id: "lingohubwebq-custom-user"`、`baseUrl: "https://example.invalid/v1"`、`model: "custom-model"`、`apiKey: "sk-test-placeholder"` → `shortId12 = "lingohubwebq"`
   - 历史残余 `.lingohub-meta.json` 记录过 `lingohub-webquota-gemini-4-neon`（已不存在于 `model-connections.json`，或其残留条目待撤回）。
2. **`native-model-slots.json`（初始 H0）**：
   - `officialSlots: []`
   - 外部有效键对应槽位（如 `agy-ext-111122223333-low: 1200` 等）
   - 全部 **24 条** `lingohubwebq` 键（`4 组前缀 × 6 种 effort`：`low`, `medium`, `high`, `minimal`, `xhigh`, 无后缀；槽位值 `1255..=1278`）
3. **验证断言矩阵**：
   - **纯孤儿场景**（`model-connections.json` 无任何映射到 `lingohubwebq` 的条目 + 历史证据确认）：`RepairLegacy` 精确删除 24 条 `lingohubwebq` 孤儿键（残留孤儿 = `0`），外部有效键与 `officialSlots` 100% 原样保留。
   - **混合同前缀保护场景**（`model-connections.json` 含用户自建 `id: "lingohubwebq-custom-user"`）：`shortId12` 活跃引用命中 `lingohubwebq`，24 条槽位键**不得被误删**，避免破坏用户自建模型选择。
   - **格式保真场景**：分别验证带 UTF-8 BOM + CRLF、无 BOM + LF、单行紧凑 JSON，以及含 JSONC 注释触发审阅/拒绝的边界用例。

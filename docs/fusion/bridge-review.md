# P2-02 实验评估报告：最小布尔值私有插件实验（`docs/fusion/bridge-review.md`）

> **工单归属**：`P2-02`（独立隔离实验，生产构建 `dist/` 增量 **`0 B`**）
> **实验文件**：`experiments/fusion/bridge/manifest.json`、`experiments/fusion/bridge/mock_stdio.mjs`、`experiments/fusion/bridge/contract.test.mjs`

---

## 1. 实验目标与最小能力边界

本实验验证一种极简“只读布尔值私有 stdio 插件”模型：仅通过标准输入/输出（NDJSON）提供**单个只读布尔查询工具** `query_mock_recovery_point`，返回虚构工作区别名是否存在模拟恢复点（`has_recovery_point: boolean`），以此检验输入校验、字符拦截、保留词约束、单次超时失败处理与零副作用隔离边界。

### 强制隔离边界（全部实测成立）

- **零真实宿主**：不连接 Tauri、Electron 或外部工作台进程。
- **零文件读写与零共享文件**：`mock_stdio.mjs` 未引入 `node:fs` 或 `node:os`，运行前后不创建任何临时或共享状态文件。
- **零网络与零端口**：不引入 `node:net`/`http`/`https`/`dgram`，不监听任何本地端口，不发起任何外网请求。
- **零账号与零手机/命令**：不读取主力账号、Cookie、Token 或系统环境变量，不调用 `node:child_process`，不具备真实恢复执行能力。

---

## 2. 关键协议与边界检验发现

1. **UTF-8 字节长度硬边界（`3,999 / 4,000 / 4,001 B`）**：
   - 使用 `Buffer.byteLength(alias, 'utf8')` 而非 JS 字符串 `.length` 进行校验。实测证实：1334 个 3 字节汉字或 1000 个 4 字节 Emoji 混拼字符在 JS `.length <= 4000` 时仍可能超出 `4,000 B` UTF-8 上限；`mock_stdio.mjs` 在 `4,000 B` 精确放行、在 `4,001 B` 直接拒绝（`INPUT_TOO_LONG`），绝不截断放行。
2. **禁用 `\r` 与全量 Unicode `Cc / Cf / Zl / Zp` 不可见字符**：
   - 特别规避了 `node:readline` 默认吞掉 `\r\n` 中 `\r` 的问题：改用底层 `Buffer` 仅按 `0x0A` 分帧，从而能同时在**原始字节帧层**与**JSON 解析后字段层**精确拦截物理 `\r`、`\\r` 转义以及 Unicode 16.0.0 UAX #44 全量 `Cc`（控制符）、`Cf`（零宽字符与双向覆盖欺骗符）、`Zl`（`U+2028`）和 `Zp`（`U+2029`）。
3. **保留词合规校验**：
   - 对完整别名及分隔符（`-` / `_` / `.` / `/` / `:` / `\`）拆分后的词元执行大小写无关检查，拦截 `auto`、`default`、`admin`、`system`、`lingohub`、`claude`、`cage`、`recovery`、`exec`、`dashboard` 等保留词。
4. **单次 stdio 超时失败处理**：
   - 模拟延迟触发客户端 `120 ms` 单次超时后立即终止子进程并返回 `STDIO_TIMEOUT`，不自动重试、不回退到不安全路径。

---

## 3. 自动化契约验证结果

- 执行命令：`node --test experiments/fusion/bridge/contract.test.mjs`
- 验证规模：**28 / 28 用例全部通过**（覆盖清单完整性、静态无副作用审计、真实 stdio 进程 `3999/4000/4001 B` 多字节边界、保留词及变体、`\r` 与全量 `Cc/Cf/Zl/Zp`、`120ms` 超时强杀、拒绝未知/写方法、零共享文件与零监听端口）。

---

## 4. 结论与后续建议

- **架构可行性**：如果智枢未来需要接入极简外部私有探针插件，本实验证实“单 stdio 进程 + 单只读布尔返回 + 4,000 B UTF-8 硬拒绝 + Unicode 16.0.0 `Cc/Cf/Zl/Zp` 双层过滤 + 单超时无重试”能够将攻击面与耦合度压到最低。
- **v2.2.0 处置结论**：当前保持在 `experiments/fusion/bridge/` 作为纯离线契约参考，**不进入生产构建与发行包**（`dist/` 与轻量 ZIP 增量严格 **`0 B`**）。若后续立项为正式插件协议，建议直接复用宿主 Rust 侧 `approval_input.rs` 同源 Unicode 校验表与 `PathGuard` 别名校验，并显式通过 `package_release` 打包白名单隔离。

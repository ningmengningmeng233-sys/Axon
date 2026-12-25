# 智枢（LingoHub）v2.2.0 外部协议与实仓契约取证（`docs/fusion/contracts.md`）

> 本文档基于对 `<EXTERNAL_TOOLS_DIR>\gemini-web2api-go`（`v4.34.1`）、`Claude-Cage`（`v0.2.6` 源码及安装包 `Cage-0.2.6-windows-amd64-setup.exe`）与 `web-quota-monitor` 插件的只读核查与实测编写，未修改任何外部仓库或运行实例。

---

## 1. 来源 B（`gemini-web2api-go v4.34.1`）`/admin/api/config` 与 Q1–Q9 实仓核实

### 1.1 `/admin/api/config` 协议与全量键核查

- **读写协议**：
  - `GET /admin/api/config`（需 `Authorization: Bearer <admin_token>`）返回 `{ "config": {...}, "deploy": {...}, "models": [...] }`。
  - `PUT /admin/api/config` 要求提交**完整解包后的内层 `config` 对象**（不支持 `PATCH`，会返回 `HTTP 405`）。因此必须先 `GET` 再修改所需字段并整份 `PUT` 回去（与 `supervisor.rs:580-628` 当前实现一致）。
- **经 `gemini-web2api-go.exe`（v4.34.1）二进制 JSON 标签与 `tools/config.backup-*.json` 实仓核实的全部 `config` 键名与单位**：

| 键名 | 类型 | 单位 / 语义 | 实仓原始/默认参考值 | 调优目标值 |
|---|---|---|---|---|
| `web_channel` | `bool` | 启用新版 `processSession` WebChannel 协议（解决旧 `StreamGenerate` 212–216B 空帧） | `false` | **`true`** |
| `auto_delete_conversation` | `bool` | 请求结束后自动清理临时会话（仅限本实例可控临时会话边界） | `false` | **`true`**（按策略） |
| `multi_turn` | `bool` | 是否启用网关多轮直传（`true` 会绕过 `prepareContextFile()` 导致 >128KB 截断） | `false` / `true` | **`false`**（红线） |
| `max_prompt_bytes` | `int` | **字节（UTF-8 B）**：网关将内联 prompt 转为 `message.txt` 附件上传的阈值 | `128000` | **`128000`** |
| `proxy_cooldown_min` | `int` | **分钟（min）**：代理失败触发熔断的冷却时长 | 原生 `120` | **`1`** |
| `request_timeout_sec` | `int` | **秒（s）**：上游单次请求总超时 | `180` | **`360`** |
| `stream_idle_timeout_sec` | `int` | **秒（s）**：大上下文/深度思考 SSE 流式空闲超时 | `0` / `90` | **`180`** |
| `stream_keepalive_sec` | `int` | **秒（s）**：流式保活心跳间隔 | `0` | `0`（按需） |
| `per_ip_concurrent` | `int` | **并发数**：单客户端 IP 允许同时在途请求数 | `5` / `8` | **`16`** |
| `per_ip_rpm` | `int` | **次/分钟**：单客户端 IP 每分钟请求限流 | `30` | **`60`** |
| `per_ip_rph` | `int` | **次/小时**：单客户端 IP 每小时请求限流（避免误报 429 `ip_slot_full`） | `80` / `240` | **`1200`** |
| `retry_attempts` | `int` | **次数**：网关内部上游重试次数 | `3` | `3` |
| `retry_delay_sec` | `int` | **秒（s）**：重试间隔 | `2` | `2` |
| `retry_on_timeout` | `bool` | 超时是否允许重试 | `true` | `true` |
| `strict_model` | `bool` | 禁止账号静默降级串模型 | `false` / `true` | `true` |
| `strict_model_cooldown_min` | `int` | **分钟（min）**：严格模型不可用冷却时长 | `300` / `120` | `120` |
| `image_upscale` | `bool` | 网页画图自动高清放大 | `false` / `true` | `true` |
| `default_model` / `impersonate` / `gemini_bl` / `gemini_bl_auto` / `retention_days` / `log_requests` / `fallback_direct` / `strict_proxy_binding` / `fallback_anon` / `anon_first` / `temporary_chat` / `firefox_fingerprint` | 各对应类型 | 网关基础指纹、日志保留与回退策略 | 见备份样本 | 保持 `GET` 原值透传 |

> **关键单位区分（严禁混淆三套预算）**：
> 1. **网关 `max_prompt_bytes = 128,000`（B）**：决定网关何时将超长文本转存为 `message.txt` 附件上传；**绝不能**把它改成 `3,800,000`！
> 2. **中转 `max_inline_prompt_bytes = 3,800,000`（B，约 3.8 MB）**：Rust `normalize.rs::MAX_INLINE_PROMPT_BYTES` 转发安全上限（入口读取硬上限 `MAX_RELAY_BODY_BYTES = 7,600,000 B`）。
> 3. **模型声明 `context_length = 1,000,000`（Tokens）**：`GET /v1/models` 与客户端 `contextTokens`/`providerContextTokens` 声明的 1M 上下文窗口。

### 1.2 Q1–Q9 实仓对照表（来源 B vs 宿主当前实现 vs `B02` 目标）

| 编号 | 调优项 | 来源 B 实仓事实（`tools/*.py` + `/admin/api/config`） | 宿主当前现状（`src-tauri/src/webquota/`） | 差距与 `B02` 落盘要求 |
|---|---|---|---|---|
| **Q1** | WebChannel 通道 + 流内空帧/瞬断恢复 | `web_channel: true`；`local-relay.py:151-169, 793-921` 识别 SSE 流内 `"no content frame"` / `"inner[31]"` / `"failure reply"`，未输出正文前静默切换 `stream=False` 两段回退（`fence_nudge` → `plain_text`）；502 瞬断等 1.5s 重试 | `supervisor.rs` **未下发** `web_channel`；`relay.rs` 对 502 显式拦截非幂等 POST（`generation_status_unknown`），尚无 SSE 流内空帧识别与可控回退 | `apply_runtime_config` 下发并核验 `web_channel=true`；`relay.rs` 在未吐出实质内容且满足非重复生成安全边界的前提下补齐 212–216B 空帧/SSE 首帧前错误识别与安全降级提示（绝不破坏非幂等 POST 防重放铁律） |
| **Q2** | `multi_turn=false` + 1M 上下文 + 超时放宽 | `multi_turn=false`、`max_prompt_bytes=128000`、`request_timeout_sec=360`、`stream_idle_timeout_sec=180`；`local-relay.py` `DEFAULT_CONTEXT_LENGTH=1000000`、`MAX_INLINE_PROMPT_BYTES=3800000` | `supervisor.rs` 已写 `multi_turn=false`, `max_prompt_bytes=128000`, `stream_idle_timeout_sec=180`，**缺 `request_timeout_sec=360`**；`normalize.rs` + `relay.rs` 已对齐 1M / 3.8MB / 7.6MB 与 Schema 精简 | `apply_runtime_config` 补齐 `request_timeout_sec=360` 并读取回验；`normalize.rs` 对齐工具输出精简与完整多轮原子组裁剪 |
| **Q3** | 临时会话自动清理 | `/admin/api/config` 支持 `auto_delete_conversation: true` | `supervisor.rs` **未下发** `auto_delete_conversation` | `apply_runtime_config` 下发 `auto_delete_conversation=true`；仅清理宿主自身实例发起且可确认的临时会话，失败仅记录退避状态不中断对话 |
| **Q4** | 单次最多 10 附件上限保护 | `local-relay.py:301-302, 523-550` `cap_attachments_in_messages` 保留最新 **9** 个附件（`image_url`, `input_image`, `file`, `input_file`, `input_audio`, `audio_url`），为 `message.txt` 预留 1 槽 | `normalize.rs` **缺失** `cap_attachments_in_messages`（仅在计价时将 `image_url` 按 64B 处理） | `normalize.rs` 补齐 `cap_attachments_in_messages`（保留最新 9 附件，旧附件替换为中文占位或按策略处理），保证不撞 400 上限 |
| **Q5** | 代理冷却与 IP 限流放宽 | `proxy_cooldown_min=1`、`per_ip_concurrent=16`、`per_ip_rpm=60`、`per_ip_rph=1200`；代理不可用时按 3s/20s 去抖调 `POST /admin/api/proxies/{id}/reset` | `supervisor.rs` 已写 `proxy_cooldown_min=1` 并实现 `reset_cooled_proxies`（3s 去抖）；**缺失** `per_ip_concurrent=16`、`per_ip_rpm=60`、`per_ip_rph=1200` | `apply_runtime_config` 统一写入三项 IP 限流参数并由 `health.rs`（12 项体检）核验生效状态 |
| **Q6** | 协议归一化与免密注入 | `developer→system`、`max_completion_tokens→max_tokens`、`tool` 缺 `name` 回填、数组 content 转文本、`/v1/models` 注入 `1M` + `supports_vision`、请求去代理、`Bearer` 自动补全 | `normalize.rs` + `relay.rs` **已基本对齐**（仅缺 `cap_attachments_in_messages`） | 保持 Rust 原生 `relay.rs` + `normalize.rs` 为唯一运行主链，消除 Python/Rust 双链漂移 |
| **Q7** | 502 双路自愈与非幂等边界 | Python 版 `local-relay.py` 对 `proxy_unavailable` 与瞬断 502 自动重试一次 | `relay.rs:409-422` 严格区分幂等方法与非幂等 POST（`generation_status_unknown` 不自动重放非幂等体）；`proxy_unavailable` 在探测本地代理连通且复位代理池后重试 | 保留 Rust 版更严格的非幂等 POST 防双计费边界，补齐代理复位状态反馈与 10s 内恢复记录 |
| **Q8** | 进程生命周期、单实例锁与端口防重绑 | `service-watchdog.py` 用 Windows `Local\...` 互斥锁 + `/_relay/health`；`local-relay.py` 设 `allow_reuse_address = (sys.platform != "win32")`；`runtime_config.py` 识别 `runtime/python/pythonw.exe` 并判空 `sys.stdout/stderr` | `supervisor.rs` 用 `kill_on_drop(true)`（缺 Win32 Job Object `KILL_ON_JOB_CLOSE` 与 macOS 进程组/管道）、无 `<state>/fusion/v1/instances/<id>/` 多实例隔离、先 bind 后释放端口 TOCTOU | B02 落地 Win32 Job Object、内核互斥锁 + `LockFileEx`/`flock`、`SO_EXCLUSIVEADDRUSE`、动态绑定 + `ReadyV1`；**禁用 `service-watchdog.py` 双开**；若在增强包涉及嵌入式 Python 才启用无窗/`pythonw` 空流防护，绝不打包进轻量 ZIP |
| **Q9** | 自定义连接器提示与前端健康核查 | 提醒清理 `gemini.google.com/customize/connectors` 残留自定义连接器（防 `Gemini Bridge` 截胡） | 无对应体检项提示 | 在 `B03` 12 项一键体检及诊断指南中提供明确提示与排查动作（非自动篡改用户网页账号配置） |

### 1.3 监控口径与网关只读管理接口（供 `B03`/`B04` 对齐）

对齐 `web-quota-monitor/sidecars/monitor/quota_service.mjs`：
- **5 小时滚动窗口**：`now - 18,000s < eventTime <= now`，仅统计成功请求（`status == 200`）；
- **回充倒计时**：`nextReleaseSec = max(0, oldest_valid_event_ts + 18000 - now)`（仅在已启用持续统计或上游可信周期存在时给出；缺失历史明确标 `unknownHistory = true`）；
- **本地网关只读端点**：`GET /admin/api/config`、`GET /admin/api/proxies`、`GET /admin/api/cookies`（均需 `Authorization: Bearer <admin_token>` 且强制直连 `no_proxy`）。

---

## 2. 来源 A（`Claude-Cage v0.2.6`）实仓协议与安装包取证

### 2.1 安装包布局与二进制边界

对 `Claude-Cage-release/Cage-0.2.6-windows-amd64-setup.exe` 只读解包核实：
- **桌面 GUI 壳**：`<InstallLocation>\Cage.exe`（`58,618,888 B`）— Electron 前端壳，**不可**作为 `agent` CLI 直接调用（实测直接传 `agent capabilities` 会返回 exit `2` / 0 字节输出）。
- **核心 CLI 与控制器**：`<InstallLocation>\resources\cage.exe`（`84,341,464 B`）— Go 编译的主二进制，**P1-01 必须锁定拼接 `<InstallLocation>\resources\cage.exe`**。
- **注册表发现键**：`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\ClaudeCage` 下的 `InstallLocation`（当前测试机未安装）。
- **环境变量红线**：`internal/cage/config.go:21` 定义 `ConfigEnv = "CLAUDE_CAGE_CONFIG"`。`P1-01` 启动子进程前必须调用 `env_remove("CLAUDE_CAGE_CONFIG")` 并保持默认配置路径（不传 `--config` 或仅传经校验的默认本机配置路径）。

### 2.2 Authenticode 证书链与离线吊销行为实测

对解包所得 `Cage.exe` 与 `resources\cage.exe` 执行 `.NET X509Chain` 整链验证与 OID 解析实测结果：

| 字段 | 实测值 |
|---|---|
| 签名状态 | `Valid`（`Signature verified.`） |
| **Signer Subject（精确比对目标）** | `CN=LI SHI HAO, O=LI SHI HAO, L=Shanghai, C=CN` |
| **OID `2.5.4.6`（Country）** | **`CN`** |
| **OID `2.5.4.10`（Organization）** | **`LI SHI HAO`** |
| Signer Thumbprint / 有效期 | `A59F72E6C99FD01D1E25A5A59C12E5FE62A71974`（`2026-11-06` ~ `2027-11-06`） |
| 中间证书（Issuer） | `CN=SSL.com Code Signing Intermediate CA RSA R1, O=SSL Corp, L=Houston, S=Texas, C=US` |
| 根证书（Root） | `CN=SSL.com Root Certification Authority RSA, O=SSL Corporation, L=Houston, S=Texas, C=US` |
| 时间戳（TimeStamper） | `CN=SSL.com Timestamping Unit 2026 E1`（由 `SSL.com Timestamping Issuing RSA CA 2` 签发） |
| AIA / OCSP / CDP | Leaf AIA: `http://cert.ssl.com/SSLcom-SubCA-CodeSigning-RSA-4096-R1.cer`；OCSP: `http://ocsps.ssl.com`；Leaf CRL: `http://crls.ssl.com/SSLcom-SubCA-CodeSigning-RSA-4096-R1.crl`；Root CRL: `http://crls.ssl.com/ssl.com-rsa-RootCA.crl` |

**离线吊销策略实测结论（指导 `P1-01` `cage_trust.rs` 实现）**：
1. 在系统 Crypto 缓存尚未预热时，`X509RevocationMode::Offline` + `EntireChain` 实测返回 `ok = False`（`RevocationStatusUnknown | OfflineRevocation`）；一旦本机通过一次联网校验缓存了 SSL.com 的中间证书与 CRL/OCSP 后，紧接着再次执行 `Offline` + `EntireChain` 返回 **`ok = True`**（无任何附加错误）。
2. 因此 `cage_trust.rs` 绝不能修改 `platform/win.rs::verify_pe_authenticode`（保护 Cloudflare 回归），必须独立实现：
   - 启用 `WTD_UI_NONE` + **`WTD_CACHE_ONLY_URL_RETRIEVAL`（`0x00001000`）**，确保验签过程零外网请求；
   - 保留 `hWVTStateData`，经 `WTHelperGetProvSignerFromChain` 读取 leaf signer 证书并精确比对 OID `2.5.4.6 == "CN"` 与 `2.5.4.10 == "LI SHI HAO"` 后再执行 `WTD_STATEACTION_CLOSE`（避免时间戳签名者或近似名误匹配）；
   - 不关闭吊销检查：当缓存缺失时明确区分提示 `CERT_E_UNTRUSTEDROOT`（缺根证书）、缺中间证书、`CERT_E_REVOCATION_OFFLINE` / `CRYPT_E_NO_REVOCATION_CHECK`（离线吊销缓存未就绪）与明确不可信状态（如吊销/篡改）。

### 2.3 双 CLI 调用与字节上限实测

实测 `resources\cage.exe`（v0.2.6）命令输出：

| 命令 | 实测退出码 | `stdout` 字节 | `stderr` 字节 | 关键响应字段核验 |
|---|---:|---:|---:|---|
| `resources\cage.exe agent capabilities` | `0` | **`55,741 B`** | `0 B` | `protocol = 1`, `version = "0.2.6"`, `status = "completed"`, `operations` 共 `102` 项，含 `name = "status"`, `mutates = false` |
| `resources\cage.exe agent call status`（无控制器） | `1` | **`457 B`** | `0 B` | `protocol = 1`, `status = "error"`, `error.code = "service_unavailable"`, `error.next_action = "service.start"` |
| **无控制器双路实测总计** | - | **`56,198 B`** | `0 B` | 距 `262,144 B`（256 KiB）上限余量 **`205,946 B`** |

- **运行态 `status` 字节上界估算**：结合 `server.go:904-938`、`safety.go:31-55` 与 `gate.go:41-58`，控制器运行态的 `GET /api/status` 返回体包含 `safety.gate`（~0.7 KiB）、`safety.report`（11 项安全检查 ≈ ~2.8 KiB）、`job` / `location`（~1 KiB）以及 `projects` / `project_groups`（常规 1~20 个项目 ≈ 2~6 KiB），典型合计约 `6~15 KiB`。因此双命令合计通常在 **`62~71 KiB`**，稳定低于 `262,144 B`（256 KiB）硬上限（`P1-01` 仍保留 256 KiB 有界流读取器拦截异常膨胀响应）。

### 2.4 退出码、双重锁定响应与正常放行判定契约

- **CLI 退出码（`cli.go:44-67`）**：
  - `0` = 成功（含 `lockedAgentRead` 路径！）
  - `1` = `operation_failed` / `service_unavailable`
  - `2` = `invalid_input` / `unknown_operation`
  - `3` = `account_locked` / `account_missing` / `user_action_required`
  - `4` = `wait_timeout`
- **关键特殊路径（`agent.go:395-407` `lockedAgentRead`）**：当控制器在运行但账号处于锁定时，agent 发出的 `GET /api/status` 会直接走 `lockedAgentRead()` 返回 **exit code `0`、`status: "completed"`、`data: { account_locked: true, ready, vm_running, network_open, network_paused, job }`**（而非 HTTP `423`）；未走该路径时 HTTP `423` 映射为 `account_locked`（若带响应头 `X-Cage-Recovery: account-missing` 则映射为 `account_missing`），HTTP `403` 映射为 `user_action_required`。
- **唯一绿灯判定条件（`server.go:904-938` + `safety.go:147-151` + `gate.go:41-58`）**：
  - 仅当 `vm_running == true && ready == true && network_open == true && network_paused == false && network_error == ""` 且 `safety.gate` 满足 `mode == "open" && policy_verified == true && fault == false && until > now` 时，才置 `environment = "running", network = "reported_open"`，且 `expiresAt = min(checkedAt + 60_000, gate.until)`。
  - 若 `gate.until` 缺失、不可解析或 `<= now`，必须强制降级并置 `expiresAt: null`，绝不展示绿灯。
  - 绝对脱敏：严禁日志记录或向前端透传原始 JSON、`projects`、`project_groups`、个人路径、出口 IP 或错误原文。

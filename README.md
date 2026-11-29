<div align="center">

<a href="https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases">
  <img src="./docs/assets/hero.png" alt="智枢（LingoHub）全机 AI 算力监控、安全 MCP 桥接与桌面审批中枢" width="100%" />
</a>

<br />
<br />

<p>
  <a href="https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases"><img src="https://img.shields.io/badge/Version-v2.0.0-10b981?style=for-the-badge" alt="Version" /></a>
  <img src="https://img.shields.io/badge/Platform-Windows%20x64-0ea5e9?style=for-the-badge&logo=windows&logoColor=white" alt="Windows x64" />
  <img src="https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-6366f1?style=for-the-badge&logo=rust&logoColor=white" alt="Tauri v2 + Rust" />
  <img src="https://img.shields.io/badge/Idle%20CPU-0.0%25-14b8a6?style=for-the-badge" alt="Idle CPU 0.0%" />
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-MIT-64748b?style=for-the-badge" alt="MIT License" /></a>
</p>

<h3>智枢（LingoHub）— 全机 AI 算力监控、安全 MCP 工作区桥接与桌面审批中枢</h3>

<p>
  <a href="#-快速下载与-3-步上手"><strong>立即下载</strong></a>
  &nbsp;·&nbsp;
  <a href="#-实机界面一览">实机界面</a>
  &nbsp;·&nbsp;
  <a href="#-发光灵珠与流量环">发光灵珠</a>
  &nbsp;·&nbsp;
  <a href="#-多通道怎么选">通道对比</a>
  &nbsp;·&nbsp;
  <a href="#-安全与架构">安全架构</a>
  &nbsp;·&nbsp;
  <a href="#-开发者本地构建">本地构建</a>
</p>

</div>

---

## ✨ 为什么做智枢（LingoHub）？

想在一个极轻的桌面中枢里，同时搞定 **全机 AI 消耗账单监控（Antigravity / Claude Code / Codex / Cursor / Ollama / LM Studio）** 和 **远程 AI 安全桥接本地项目**，又不忍受黑框命令行、卡顿和高内存占用？**智枢（LingoHub）** 把黑曜光学桌面仪表板、标准 **MCP Streamable HTTP** 本地工作区桥接、多通道穿透和桌面高危审批护盾，全部装进了一个 **~10 MB** 的绿色单文件里。

<table>
  <tr>
    <td width="50%" valign="top">
      <h4>⚡ 极致轻量 · 静止 0% CPU + 原生冻结省内存</h4>
      <p>Windows 单文件仅约 <strong>10 MB</strong>，无需安装即可运行；小球与边框内置事件驱动休眠，隐藏面板自动调用 WebView2 原生 <code>TrySuspend</code> 冻结、大仪表板自动回收内存，日常静置 <strong>0.0% CPU</strong>。</p>
    </td>
    <td width="50%" valign="top">
      <h4>🔮 7 款光球与 4 套精选黑曜光学皮肤</h4>
      <p>默认搭载 <strong>黑曜光学（Obsidian Prism）近场棱镜色散边框</strong> 与 <strong>黑曜光棱晶球</strong>，并内置 6 款开源 WebGL 光球（彗星极光环 / 特斯拉离子球 / 球内微缩星河 / 琉璃液珠球 / 水波光学焦散 / 量子钛金虹彩）与自定义头像皮肤。</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h4>🛡️ 一次审批 · 动态可视 · 随时撤回</h4>
      <p>常规操作支持「信任本工作区（持久记忆）」告别反复弹窗；高危红线强制弹窗拦截；主面板内置<strong>最近动态流水</strong>与 5m / 15m 文件检查点一键撤回，改错随时回滚。</p>
    </td>
    <td width="50%" valign="top">
      <h4>🌐 开箱免注册 · 一键适配主流 AI</h4>
      <p>默认即用免注册 <strong>Cloudflare HTTP/2</strong> 通道，同时集成原生 Rust <strong>ngrok</strong>、<strong>Tailscale</strong> 与自建中转；支持 Cursor / Cherry Studio / Bearer 头 / OAuth PIN 一键复制与多路代理自动竞速自愈。</p>
    </td>
  </tr>
</table>

---

## 📸 实机界面一览

<div align="center">
  <img src="./docs/assets/showcase-ui.png" alt="深色烟熏与浅色瓷白磨砂主面板及无边框亚克力安全审批窗" width="100%" />
</div>

- **深浅双主题磨砂主面板**：实时监控 Token 消耗速率、`ETag` 缓存节省量、Top Tools 排行与**最近动态流水**（支持单步一键撤销），点击工作区名称可秒切最近项目，一键复制适配 Cursor / Cherry Studio / ChatGPT & Claude 网页版（含 OAuth 5 分钟 PIN 配对）。
- **无边框亚克力安全审批窗**：常规命令（黄）支持微调后放行并记住工作区；高危红线（红）锁定禁止免审，守住磁盘与系统底线。

---

## 🔮 六款开源发光灵珠与流量环

<div align="center">
  <img src="./docs/assets/showcase-orbs.png" alt="六套 MIT 开源 WebGL 发光灵珠材质及网速变色与悬浮流量环演化" width="100%" />
</div>

> 内置光球着色器致谢以下 MIT 开源项目：`DavidHDev/react-bits`（彗星极光环）、`zzzzshawn/orbkit`（SHDR-13 离子球 / SHDR-32 微缩星河 / SHDR-16 水波焦散 / SHDR-11 量子钛金）、`weeeha/AI-Orb`（琉璃液珠球）。右键小球或打开设置即可秒换。

<details>
<summary><strong>🎨 展开查看完整「九色状态速查表」</strong></summary>

<br />

| 分类 | 颜色表现 | 触发条件与含义 |
| --- | --- | --- |
| **系统状态** | 🔘 冷灰蓝（静止休眠） | 通道未启动 / 已停止，几乎 `0% CPU` |
| **系统状态** | 🟡 暖金 + 天蓝（外圈旋转） | 通道正在启动或探活连接中 |
| **系统状态** | 🟠 琥珀橙黄（缓慢呼吸） | 网络波动，后台正在自动自愈重连 |
| **系统状态** | 🔴 玫红 + 右上角小红点 | 有高危或待确认的**安全审批**（最高优先级） |
| **在线网速** | 🟢 翡翠青绿 | 网络流畅（延迟 ≤ 220ms） |
| **在线网速** | 🟡 青绿偏暖金 | 延迟中等（220ms ~ 800ms） |
| **在线网速** | 🟠 焦橙偏红 | 网络较慢（≥ 800ms，建议换代理节点或切 Cloudflare） |
| **实时流量** | 🔵 电光靛蓝（外环亮 1/4 ~ 半圈） | AI 正在执行任务或轻～中等 Token 流量 |
| **实时流量** | 🟣 炽紫品红 + 流金（外环接近 360°） | 大流量爆发 / 高频密集调用 |

> 拖入任意图片到小球即可自定义图片皮肤；拖入文件夹可直接热切换当前工作区。

</details>

---

## 🚀 快速下载与 3 步上手

前往右侧 **[Releases 页面](https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases)** 选择适合你的 Windows 64 位绿色便携包：

| 版本 | 压缩包体积 | 适合人群 |
| --- | :---: | --- |
| **`portable-full.zip`（推荐）** | **~22 MB** | **国内新手开箱即用**：已内置官方 `cloudflared.exe`，不开梯子也能解压双击 0 秒起通道 |
| **`portable-lite.zip`** | **~4.2 MB** | **极简轻量党**：仅单文件，首次用 Cloudflare 时自动下载组件（含多源镜像兜底）；用 ngrok / Tailscale 无需下载 |

### 三步连上你的 AI

1. **解压双击**：解压到任意目录，双击运行 `LingoHub.exe`。
2. **选目录并启动**：点桌面悬浮球打开主面板 → 点「选目录」开放指定文件夹 → 点 **「启动」**（默认免注册 Cloudflare，几秒变绿）。
3. **复制贴给 AI**：点面板 **「复制」**（下拉可切换通用 JSON / 接口地址 / Token 格式），贴进你的 AI 客户端 MCP 配置即可开始干活。

> [!TIP]
> **首次运行遇到 Windows 蓝框提示「Windows 已保护你的电脑」？**  
> 个人免费开源软件未购买商业代码签名证书，Windows SmartScreen 会弹出常规提醒。点击左下角 **「更多信息」→「仍要运行」** 即可（全部源码公开透明，且发布页附带 `SHA256SUMS.txt` 可自行校验）。

---

## 🌐 多通道怎么选？

| 通道 | 免注册？ | 固定域名？ | 适用场景与特点 |
| --- | :---: | :---: | --- |
| **Cloudflare（默认推荐）** | ✅ 免注册 | 可选（填 Token 固定） | 国内直达延迟低、免账号上手最快 |
| **ngrok** | 需免费账号 | ✅ 免费 1 个固定域名 | 内置原生 Rust 客户端，不用每次换链接，多路代理自动兜底 |
| **Tailscale Funnel** | 需登录客户端 | ✅ 永久 `.ts.net` | 点对点加密稳定，适合已有 Tailscale 组网用户 |
| **自建中转 / 仅本机** | ✅ 无需 | 自定义 / `127.0.0.1` | 适合自有 `frpc` 服务器，或仅给本机桌面 AI 使用 |

---

## 🔐 安全与架构

<div align="center">
  <img src="./docs/assets/architecture.png" alt="智枢（LingoHub）端到端安全桥接架构图" width="100%" />
</div>

- **纯本地、零隐私上传**：项目代码、日志与统计均保存在本地，凭证通过 **Windows DPAPI** 本机加密存储。
- **绿色便携隔离**：同目录带有 `portable.flag` 时，所有运行数据统一收敛在同级 `data/` 文件夹，删除目录即彻底卸载不留残留。

---

## 🛠️ 开发者本地构建

<details>
<summary><strong>点击展开开发、测试与一键打净版发布包命令</strong></summary>

<br />

环境要求：Node.js 22+、Rust stable（Windows 需 MSVC 与 WebView2）。

```bash
# 1. 安装前端依赖并跑测试 + 体积门禁（< 100 KB）
npm install
npm test
npm run build
node scripts/check_release_bundle.mjs

# 2. 运行 Rust 单元测试与集成测试并编译 Release
cd src-tauri
cargo test
cargo build --release --bin LingoHub --features custom-protocol

# 3. 返回根目录一键生成零隐私双版压缩包与 SHA256SUMS.txt
cd ..
node scripts/package_release.mjs
```

</details>

---

<div align="center">

如果智枢（LingoHub）帮到了你，欢迎点一颗 ⭐ **Star** 支持！

Made with ❤️ by [ningmengningmeng233-sys](https://github.com/ningmengningmeng233-sys) · Released under the [MIT License](./LICENSE)

</div>

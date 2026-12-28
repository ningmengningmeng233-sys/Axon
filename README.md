<div align="center">

<a href="https://github.com/ningmengningmeng233-sys/Axon/releases">
  <img src="./docs/assets/hero.png" alt="智枢（Axon）— 中文用户的 AI 额度总管 + 本地安全连接器" width="100%" />
</a>

<br />
<br />

<p>
  <a href="https://github.com/ningmengningmeng233-sys/Axon/releases"><img src="https://img.shields.io/badge/Version-v2.4.0-10b981?style=for-the-badge" alt="Version v2.4.0" /></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-MITNC--1.0%20免费非商用-f59e0b?style=for-the-badge" alt="License MITNC-1.0 Non-Commercial" /></a>
  <img src="https://img.shields.io/badge/Windows-≤6MiB%20绿色便携版-0ea5e9?style=for-the-badge&logo=windows&logoColor=white" alt="Windows Portable <= 6 MiB" />
  <img src="https://img.shields.io/badge/macOS-通用版%20(M1~M4%20%2B%20Intel)-6366f1?style=for-the-badge&logo=apple&logoColor=white" alt="macOS Universal" />
  <img src="https://img.shields.io/badge/Idle%20CPU-&lt;%200.5%25-14b8a6?style=for-the-badge" alt="Idle CPU < 0.5%" />
</p>

<h3>智枢（Axon）— 中文用户的 AI 额度总管 + 本地安全连接器</h3>

<p>
  <a href="#下载与-3-步上手"><strong>下载与上手</strong></a>
  &nbsp;·&nbsp;
  <a href="#核心能力一览">核心能力</a>
  &nbsp;·&nbsp;
  <a href="#新手教程索引">新手教程</a>
  &nbsp;·&nbsp;
  <a href="#界面与悬浮球体验">界面与悬浮球</a>
  &nbsp;·&nbsp;
  <a href="#安全隐私与杀毒误报说明">安全与申诉</a>
</p>

</div>

---

## 为什么做智枢（Axon）？

想让 **Muse、Gemini 网页版或云端 AI** 安全操作你本地的一个文件夹，又担心 AI 乱删文件、乱跑命令？出门想通过微信让家里的电脑干活，却怕电源休眠或临时线路断线卡住？想一眼看清电脑上 **DSH 各渠道与 Z Code 还剩多少额度、今天花了多少钱**，又不想折腾黑框命令行？

**智枢（Axon）v2.4.0** 是 **中文用户的 AI 额度总管 + 本地安全连接器**，支持 Windows 与 macOS 双平台。它把「云电脑 / 微信 / Gemini / 手机连接向导」「三按钮减负安全审批」「2 倍超采样清透液态玻璃悬浮球与 4 套主题皮肤」「本地后悔药一键还原」全部装进一个 6 MiB 以内的轻量桌面应用里。

---

## 下载与 3 步上手

前往 **[Releases 发布页](https://github.com/ningmengningmeng233-sys/Axon/releases)** 选择对应系统的安装包或便携压缩包：

| 平台与产物 | 体积 / 架构说明 | 适合人群与说明 |
| :--- | :---: | :--- |
| **Windows 轻量精简版** | **≤ 6 MiB**（`.zip`） | 64 位 Windows 10 / 11，解压即用，不含 Pinky、Gemini 扩展与 `cloudflared` 组件，附 `portable.flag` 与新手教程 |
| **Windows 开箱即用版** | 完整附件包（`.zip`） | 已预置 `cloudflared` 免注册组件与独立 `智枢-网页桥扩展/` 文件夹 |
| **智枢 · 网页桥扩展** | 独立扩展包（`.zip`） | 文件名 `智枢-网页桥扩展.zip`，内含 Chrome/Edge 与 Firefox 双端包，支持 Gemini 审批/中继与全站套餐额度自动同步，免装 Python |
| **macOS 通用版** | **M1 / M2 / M3 / M4 + Intel**（`.dmg` / `.zip`） | 双架构原生支持，内置一键放行脚本与 macOS 15+ 指引 |

### Windows：3 步打开
1. **完整解压**：把压缩包「全部解压缩」到桌面或常用文件夹（不要在压缩软件预览窗口里直接双击）。
2. **双击放行**：运行 `Axon.exe`；若遇蓝框「Windows 已保护你的电脑」，点击 **「更多信息」→「仍要运行」**（极少数精简系统若提示缺 WebView2，按中文弹窗点「是」安装一次微软官方组件即可）。
3. **连接使用**：点击桌面发光「智枢悬浮球」打开主面板 → 点 **「选文件夹」** → 打开 **「连接向导」**，按需接入 Muse 云电脑、微信官方通道、Gemini 网页版/桌面端或 Pinky 控手机；想随时暂停全部远程操作，点击 **「断开」**（提示「立刻断开云端连接」），恢复时点 **「已断开 · 点此恢复」** 即可。

### macOS：3 步打开（含 macOS 15+ 放行流程）
1. **拖入应用程序**：打开 `.dmg` 或解压 `.zip`，将 `智枢.app` 拖进 **「应用程序（Applications）」** 文件夹。
2. **首次系统放行（macOS 15 及以上适用）**：先双击一次 `智枢.app` 并点提示框里的「完成」，随后打开 **「系统设置」→「隐私与安全性」**，滑到页面最下方找到拦截提示点 **「仍要打开」**，在二次确认框中再次点击 **「仍要打开」** 并输入开机密码（也可直接运行同目录的一键放行 `.command` 脚本）。
3. **开始使用**：屏幕右上角出现发光「智枢悬浮球」，点击即可打开主面板。

---

## 核心能力一览

<table>
  <tr>
    <td width="50%" valign="top">
      <h4>三按钮减负安全审批 + 一键断开</h4>
      <p>默认普通文件修改顺畅放行，遇到删除、命令执行或敏感动作时弹出清晰中文确认窗（上方「AI 自己说的」，下方「智枢核实的客观事实」）：普通文件动作提供「不同意 / 始终允许此文件夹 / 同意这一次」，安全命令行提供「不同意 / 允许同类命令（如 npm test）/ 同意这一次」，复杂解释器或高危动作严格仅保留「不同意 / 同意这一次」。45 秒内点同意同一轮直接出结果，超时转挂起并每 10 分钟轻提醒。主面板与菜单统一提供「断开 / 已断开 · 点此恢复」开关，随时「立刻断开云端连接」。</p>
    </td>
    <td width="50%" valign="top">
      <h4>2x 清透悬浮球 + Glisse 液态玻璃 4 套皮肤</h4>
      <p>全面移除旧版球底黑药丸与展开收银明细，重铸 2 倍物理像素超采样水晶玻璃球与 1.5px 纤细呼吸光环，悬停展开呈现流光波形曲线与当前币种今日状态。保留「黑曜光学」「暖炭玄岩」「白昼冷晶」「烟熏玻璃」4 套经典皮肤并原生融入 Glisse 液态玻璃边缘高光、弹簧按压手感与单路系统真磨砂，支持窗口原生态高清缩放，静态待机 CPU 占用低于 0.5%。</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h4>把 Muse 接进微信 + 出门 6 项防卡自检</h4>
      <p>走「微信 → Muse → 智枢 → 家里电脑」单链路，不另建第二个微信机器人。向导提供腾讯官方 iLink 通道 3 步说明与一键复制部署话术，并实时体检 6 项出门稳连条件：固定公网网址、已允许 AI 改文件并开启「始终允许此文件夹」、自动重连开启、Windows 插电不自动休眠（附一键关闭命令）、未处于断开状态且授权有效、暂停自动更新 7 天。</p>
    </td>
    <td width="50%" valign="top">
      <h4>Gemini 网页额度中继 + 网页桥扩展 + Pinky 控手机</h4>
      <p>内置「网页额度（WebQuota）」本地中继：把你在浏览器已登录的 Gemini 网页额度转成本机 OpenAI 兼容接口（默认仅监听 `127.0.0.1` 独立端口，含 100 万上下文窗口保护、工具调用精简与流式透传，支持一键接入 AGY Lab / 原版 Antigravity 及 Cherry Studio / Chatbox，也可按需开启独立密钥的远程路径）。同时提供可停用的「智枢 · 网页桥」扩展（支持 Gemini 页内审批与全网 AI 套餐余额自动同步）与 Pinky 控手机、本机 DSH / Z Code 额度排序、中转站验真及本地「后悔药」一键还原。</p>
    </td>
  </tr>
</table>

---

## Gemini 网页额度中继（WebQuota）4 步上手

想把浏览器里登录的 `gemini.google.com` 网页额度直接给反重力（AGY Lab / 原版 Antigravity）、Cherry Studio 或 Chatbox 使用，无需自己折腾命令行：

1. **打开开关**：打开智枢主面板 → 切换到 **「网页额度」** 页面并开启开关。轻量版首次会自动按需下载并 SHA-256 校验网关组件（若本机 `127.0.0.1:8084` 已有健康中继则自动复用，不重复启动）。
2. **同步登录状态**：在浏览器安装独立扩展包 `智枢-网页桥扩展` 并登录 `gemini.google.com`，打开扩展面板勾选 **「Gemini 额度中继」**（默认关闭，支持多账号序号 `[0, 1, 2...]`；Cookie 仅直传本机网关数据库，不写入浏览器扩展存储或智枢日志）。
3. **发一句话测通**：回到智枢「网页额度」向导点击 **「发一句话测通」**，看到正常回复即表示本地通道已打通。
4. **一键接入工具**：点击 **「一键接入 AGY Lab」** 或 **「一键接入原版 Antigravity」**（改前自动创建 `.bak-axon-*` 备份，支持一键还原），也可复制带本地密钥的接入地址填入 Cherry Studio / Chatbox；如需在外网使用，可在页内单独开启「对外开放」并复制专用远程密钥（关闭或匿名隧道时远程路径统一返回 404）。

---

## 新手教程索引

以下 4 份纯白话教程已随 Windows 轻量便携版与 Mac 发布包一并提供（位于 `./docs/新手教程/`）：

1. [第 1 步：Windows 与 Mac 3 步打开指南](./docs/新手教程/1-先看我-3步打开智枢.txt) — 含 SmartScreen、WebView2 中文弹窗、杀毒加白、macOS 15+ 放行与 4 套液态玻璃皮肤说明
2. [第 2 步：连接 Muse、微信、Gemini 与 Pinky 控手机](./docs/新手教程/2-云电脑用户-把智枢连到Muse.txt) — 选文件夹、三按钮审批、微信 6 项出门防卡自检、智枢 · 网页桥扩展与 Pinky 控手机指引
3. [第 3 步：DSH 与 Z Code 用户看额度和花费](./docs/新手教程/3-DSH与ZCode用户-看额度和花费.txt) — 分渠道余量、悬浮球流光波形与多币种显示、本地密钥零上传说明
4. [第 4 步：连不上或被断开怎么办（8 条自查表）](./docs/新手教程/4-连不上怎么办-8条自查表.txt) — 按「现象 → 原因 → 点哪个按钮」逐条自查排障

---

## 界面与悬浮球体验

<div align="center">
  <img src="./docs/assets/showcase-ui.png" alt="智枢（Axon）主面板、安全审批窗与液态玻璃界面展示" width="100%" />
</div>

<br />

<div align="center">
  <img src="./docs/assets/showcase-orbs.png" alt="智枢内置多款 2x 清透光球皮肤与呼吸状态效果" width="100%" />
</div>

---

## 安全隐私与杀毒误报说明

- **密钥零上传、不进日志**：本机 DSH / Z Code / Pinky 密钥均加密保存在本地保险库或系统钥匙串中，仅在本机按需向对应接口查询或转发，绝不上传至无关第三方服务器、不传给前端明文显示、也不写入脱敏诊断日志。
- **绿色便携 `portable.flag`**：Windows 便携版同目录存在 `portable.flag` 时，所有配置、本地加密凭据与记录全部保存在同级 `data/` 文件夹内，不写系统注册表，删除软件文件夹即可彻底清除；Mac 版配置与凭据保存在本机系统安全目录与钥匙串中。
- **发版文件校验与误报申诉**：每次发布均随附 `SHA256SUMS.txt` 及各压缩包对应的 `.sha256` 校验文件。因暂未购买商业代码签名证书，部分安全软件可能出现误报拦截——如遇 360 安全卫士、火绒安全或腾讯电脑管家拦截，可参考 **[杀毒软件误报申诉与加白操作清单](./docs/误报申诉操作清单.md)** 提交官方误报反馈或临时加入信任区。
- **第三方开源组件致谢**：本软件在保留各自开源许可与署名要求的前提下借鉴或适配了 `0kzh/glisse`、`Sword-New-New/Gemini-Bridge` 与 `zexadev/gemini-web2api-go` 的相关设计实现，完整声明与许可全文详见 **[THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md)**。

---

## 免费开源与非商用声明（防倒卖）

- **完全免费，切勿付费购买**：智枢（Axon）为免费开源软件，官方唯一免费发布渠道为 **[GitHub Releases](https://github.com/ningmengningmeng233-sys/Axon/releases)**。如果你是在闲鱼、淘宝、小红书或其他第三方渠道**付费购得**本软件，说明遭遇了违规倒卖，请立即申请退款并举报。
- **许可协议（`MITNC-1.0` 非商用许可）**：本项目根目录代码与发行包采用 **[MIT Non-Commercial License (MITNC-1.0)](./LICENSE)**，欢迎个人学习、日常使用、修改与免费分享；未经作者书面许可，**严禁任何形式的商业售卖、付费打包、改名换皮或二次收费分发**。
- **第三方开源组件**：`THIRD_PARTY_NOTICES.md` 与 `gemini-extension/LICENSE` 所列第三方开源组件继续严格遵循各自原始开源协议（MIT / Apache-2.0 / GPL-3.0 独立外部进程）。
- **个人数据安全**：切勿将自己电脑运行时生成的 `data/config.json` 与 `data/secrets.enc` 发给他人。

## 本地构建与打包校验

<details>
<summary><strong>展开查看研发环境构建与打包校验命令（供维护人员使用）</strong></summary>

```bash
# 1. 前端类型检查、单测、生产构建与资源完整性校验（含 840 KiB 预算检查）
npx tsc --noEmit
npm test
node --test src/shared/glisse_glass.test.ts src/approve/approve.test.ts src/ball-menu/ball_menu.test.ts
node gemini-extension/build.mjs
node gemini-extension/test_frontend.mjs
npm run build
node scripts/check_release_bundle.mjs

# 2. Windows 轻量便携版 + 开箱即用版 + 独立智枢 · 网页桥扩展包打包（自动校验 <= 6 MiB 与隐私白名单）
node scripts/package_release.mjs

# 3. macOS 通用版打包（在 macOS Runner / 本机执行）
bash scripts/package_release_mac.sh
```

</details>

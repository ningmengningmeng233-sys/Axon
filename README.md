<div align="center">

<a href="https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases">
  <img src="./docs/assets/hero.png" alt="智枢（LingoHub）— 面向 AI 新手的跨平台桌面安全连接与本机额度管家" width="100%" />
</a>

<br />
<br />

<p>
  <a href="https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases"><img src="https://img.shields.io/badge/Version-v2.0.0-10b981?style=for-the-badge" alt="Version" /></a>
  <img src="https://img.shields.io/badge/Windows-≤5MB%20绿色便携版-0ea5e9?style=for-the-badge&logo=windows&logoColor=white" alt="Windows Portable <= 5 MB" />
  <img src="https://img.shields.io/badge/macOS-通用版%20(M1~M4%20%2B%20Intel)-6366f1?style=for-the-badge&logo=apple&logoColor=white" alt="macOS Universal" />
  <img src="https://img.shields.io/badge/Idle%20CPU-&lt;%201.0%25-14b8a6?style=for-the-badge" alt="Idle CPU < 1%" />
</p>

<h3>智枢（LingoHub）— 面向 AI 新手的跨平台桌面安全连接与本机额度管家</h3>

<p>
  <a href="#-下载与-3-步上手"><strong>下载与上手</strong></a>
  &nbsp;·&nbsp;
  <a href="#-核心能力一览">核心能力</a>
  &nbsp;·&nbsp;
  <a href="#-新手图文教程索引">新手教程</a>
  &nbsp;·&nbsp;
  <a href="#-实机界面与光球">实机界面</a>
  &nbsp;·&nbsp;
  <a href="#-安全隐私与杀毒误报说明">安全与申诉</a>
</p>

</div>

---

## ✨ 为什么做智枢（LingoHub）？

想让 **Muse 等云电脑** 安全操作你本地的一个文件夹，又担心 AI 乱删文件、乱跑命令？想一眼看清电脑上 **DSH 各渠道与 Z Code 还剩多少额度、今天实扣和估算花了多少钱**，又不想折腾黑框命令行？

**智枢（LingoHub）** 是一款专为普通用户和 AI 新手打造的 **Windows + macOS 跨平台桌面安全连接与本机额度管家**。它把「云电脑连接向导」「改文件前先问我安全审批」「本机额度与今日花费悬浮球」「本地后悔药一键还原」全部装进一个极致轻巧的桌面应用里。

---

## 🚀 下载与 3 步上手

前往 **[Releases 发布页](https://github.com/ningmengningmeng233-sys/LingoBall-v2/releases)** 选择对应系统的试验版压缩包：

| 平台与版本 | 体积 / 架构说明 | 适合人群与获取方式 |
| :--- | :---: | :--- |
| **Windows 轻量便携版** | **≤ 5 MB**（`.zip`） | 64 位 Windows 10 / 11，解压即用，内置新手图文教程与绿色标记 `portable.flag` |
| **Windows 开箱即用版** | 按需构建（`.zip`） | 已预置免注册线路备用组件，适合无网络下载组件环境 |
| **macOS 通用版** | **M1 / M2 / M3 / M4 + Intel**（`.dmg` / `.zip`） | 双架构原生支持，内置一键放行脚本与 macOS 15+ 指引 |

### Windows：3 步打开
1. **完整解压**：把压缩包「全部解压缩」到桌面或常用文件夹（不要在压缩软件预览窗口里直接双击）。
2. **双击放行**：运行 `LingoHub.exe`；若遇蓝框「Windows 已保护你的电脑」，点击 **「更多信息」→「仍要运行」**（极少数精简系统若提示缺 WebView2，按中文弹窗点「是」安装一次微软官方组件即可）。
3. **连接使用**：点击桌面发光「智枢悬浮球」打开主面板 → 点 **「选文件夹」** → 点 **「连接向导」**，按需选择 **「装 Tailscale（要注册，但最稳）」** 或 **「免注册线路（10 秒就通，偶尔会断）」**，一键复制连接地址粘贴给 Muse 即可。

### macOS：3 步打开（含 macOS 15+ 放行流程）
1. **拖入应用程序**：打开 `.dmg` 或解压 `.zip`，将 `智枢试验版.app` 拖进 **「应用程序（Applications）」** 文件夹。
2. **首次系统放行（macOS 15 及以上适用）**：先双击一次 `智枢试验版.app` 并点提示框里的「完成」，随后打开 **「系统设置」→「隐私与安全性」**，滑到页面最下方找到拦截提示点 **「仍要打开」**，在二次确认框中再次点击 **「仍要打开」** 并输入开机密码（也可直接运行同目录的一键放行 `.command` 脚本）。
3. **开始使用**：屏幕右上角出现发光「智枢悬浮球」，点击即可打开主面板。

---

## 🧩 核心能力一览

<table>
  <tr>
    <td width="50%" valign="top">
      <h4>🔗 Muse 等云电脑连接 +「改文件前先问我」</h4>
      <p>向导主推 Muse 云电脑，并排提供「装 Tailscale」与「免注册线路」，同时折叠支持 Cursor / Claude Code / Cherry Studio 等常见软件。云电脑首次成功连接时悬浮球自动冒泡「云电脑已经连上了」；高风险动作自动弹出不限时的中文安全审批窗，清晰拆开「AI 自己说的」和「智枢核实的客观事实」，点「同意这一次」或「不同意」全由你做主。</p>
    </td>
    <td width="50%" valign="top">
      <h4>💰 本机 DSH / Z Code 额度与悬浮球花费</h4>
      <p>默认自动读取本机 DSH 多渠道与 Z Code 套餐余量，按「最快用完」排在最前；不支持在线查询余额的渠道会如实提示「这个渠道暂时查不到余额」。悬浮球收起时仅显示简短金额，鼠标悬停展开显示「今天实扣 ¥x.xx · 约值 ¥x.xx」——实扣按当日余额变化累计且充值重设基准防负数，包月套餐仅计估算约值。</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h4>💊 本地「后悔药」一键还原</h4>
      <p>AI 修改或删除本地文件前自动留下本地备份快照，支持主面板「撤回 5m / 15m」及「后悔药」列表逐条还原（重启软件后记录依然完整保留，还原前带二次确认防误点）。</p>
    </td>
    <td width="50%" valign="top">
      <h4>⚡ 轻巧低耗 · 空闲低占用</h4>
      <p>桌面悬浮球与面板采用事件驱动按需渲染，后台静置空闲 CPU 占用低于 1%；支持深浅四套玻璃主题与多种内置光球皮肤，日常挂在桌边轻盈不卡顿。</p>
    </td>
  </tr>
</table>

---

## 📚 新手图文教程索引

以下 4 份纯白话教程已随 Windows 轻量便携版与 Mac 发布包一并提供（位于 `./docs/新手教程/`）：

1. [第 1 步：Windows 与 Mac 3 步打开指南](./docs/新手教程/1-先看我-3步打开智枢.txt) — 含 SmartScreen、WebView2 中文弹窗、杀毒加白与 macOS 15+ 放行
2. [第 2 步：云电脑用户把智枢连到 Muse](./docs/新手教程/2-云电脑用户-把智枢连到Muse.txt) — 选文件夹、Tailscale vs 免注册线路对比、其他云电脑通用用法与试用指令
3. [第 3 步：DSH 与 Z Code 用户看额度和花费](./docs/新手教程/3-DSH与ZCode用户-看额度和花费.txt) — 分渠道余额、实扣 vs 约值规则与密钥本机安全说明
4. [第 4 步：连不上怎么办（8 条自查表）](./docs/新手教程/4-连不上怎么办-8条自查表.txt) — 按「现象 → 原因 → 点哪个按钮」逐条自查排障

---

## 📸 实机界面与光球

<div align="center">
  <img src="./docs/assets/showcase-ui.png" alt="智枢（LingoHub）主面板与安全审批窗实机展示" width="100%" />
</div>

<br />

<div align="center">
  <img src="./docs/assets/showcase-orbs.png" alt="智枢内置多款光球皮肤与状态变色效果" width="100%" />
</div>

---

## 🔐 安全隐私与杀毒误报说明

- **密钥零上传、不进日志**：本机 DSH / Z Code 密钥仅在电脑内存里用于向对应官方余额接口查询余量，绝不上传至第三方服务器、不传给前端页面显示、也不写入任何日志或诊断摘要。
- **绿色便携 `portable.flag`**：Windows 便携版同目录存在 `portable.flag` 时，所有配置、本地加密凭据与记录全部保存在同级 `data/` 文件夹内，不写系统注册表，删除软件文件夹即可彻底清除；Mac 版配置与凭据保存在本机系统安全目录与钥匙串中。
- **发版文件校验与误报申诉**：每次发布均随附 `SHA256SUMS.txt` 校验文件。因内部试验版未购买商业代码签名证书，部分安全软件可能出现误报拦截——如遇 360 安全卫士、火绒安全或腾讯电脑管家拦截，可参考 **[杀毒软件误报申诉与加白操作清单](./docs/误报申诉操作清单.md)** 提交官方误报反馈或临时加入信任区。

---

## 🛠️ 内部试验版说明与本地构建

- 本软件为「智枢 试验版」内部受邀体验版本，请勿反编译、拆包修改、改名换壳或二次商业分发；切勿将自己电脑运行时生成的 `data/config.json` 与 `data/secrets.enc` 发给他人。

<details>
<summary><strong>展开查看研发环境构建与打包校验命令（供维护人员使用）</strong></summary>

```bash
# 1. 前端类型检查、单测、生产构建与资源完整性校验
npx tsc --noEmit
npm test
npm run build
node scripts/check_release_bundle.mjs

# 2. Windows 轻量便携版打包（自动校验 <= 5 MB 与教程白名单）
node scripts/package_release.mjs

# 3. macOS 通用版打包（在 macOS Runner / 本机执行）
bash scripts/package_release_mac.sh
```

</details>

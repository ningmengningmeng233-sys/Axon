import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';

const root = process.cwd();
const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
const version = pkg.version || '2.0.0';
const exePath = path.join(root, 'release-portable', 'LingoHub.exe');
assert.ok(fs.existsSync(exePath), `Missing built binary at ${exePath}`);

const outDir = path.join(root, 'release-dist');
const stageRoot = path.join(outDir, '_stage');
fs.rmSync(stageRoot, { recursive: true, force: true });
fs.mkdirSync(outDir, { recursive: true });
// Clean legacy / superseded zip artifacts if present
for (const entry of fs.readdirSync(outDir)) {
  if (/^(LingoBall-v2-.*|LingoHub-v.*-win-x64-portable-.*|智枢试验版-.*)\.zip$/i.test(entry)) {
    fs.rmSync(path.join(outDir, entry), { force: true });
  }
}

const APP_FOLDER_NAME = '智枢试验版';

const quickStartTxt = '\uFEFF' + [
  `智枢 试验版（LingoHub v${version} · Windows 64 位绿色即开即用版）`,
  '==============================================================',
  '',
  '【给新朋友的使用提示（收到压缩包后必看）】',
  '1. 请先把本压缩包「全部解压缩」到桌面或任意非系统盘文件夹（不要直接在压缩软件预览窗口里双击运行）。',
  '2. 打开解压后的「智枢试验版」文件夹，双击运行里面的 LingoHub.exe 即可，无需安装、无需额外配置运行库。',
  '   * 若 Windows 弹出蓝框「Windows 已保护你的电脑」，因为内部试验版未购买商业签名证书，',
  '     点击左下角「更多信息」->「仍要运行」即可。',
  '   * 极少数精简版 Windows 10 若提示缺少 WebView2，搜索下载微软官方「Edge WebView2 Runtime」安装一次即可。',
  '',
  '【3 步上手核心功能】',
  '1. 启动后桌面会出现一个发光的「智枢悬浮球」，点击即可打开主面板。',
  '2. 点「选目录」挑选一个你想交给 AI 处理的工作文件夹 -> 点连接条里的「启动」（默认免账号开启 Cloudflare 通道，几秒变绿）。',
  '   * 若使用「开箱即用版」，内置通道组件已经打包好，开箱即用无需下载。',
  '3. 点「复制」，将生成的 MCP 地址粘贴到你的云电脑或桌面 AI 客户端（Muse / Cursor / Claude Code / Cherry Studio 等）即可！',
  '   * 手机控制或电脑软件分享：点「连接向导」，支持同 Wi-Fi 扫码 + 自动 6 位口令加锁（无需折腾 Tailscale）。',
  '',
  '【授权声明与防盗说明】',
  '- 本软件为「智枢 试验版」内部测试授权版，仅限受邀人员直接运行体验；',
  '- 已开启防调试、防拆包改造及核心资源完整性校验，严禁反编译、拆包修改、改名换壳或任何形式的二次开发与商业分发。',
  '- 同目录下的 portable.flag 代表绿色便携模式：所有配置、密钥和日志都存在同级 data/ 文件夹里，不写入电脑注册表；想卸载时直接删掉整个文件夹即可。',
  '- 注意：切勿把你自己运行后生成的 data/config.json 与 data/secrets.enc 发给他人，以免个人配置与口令外泄。',
  '- 遇到连不上时，可在主面板「设置 -> 运行日志」点击「复制脱敏诊断摘要」（会自动隐藏全部密码与令牌）发给提供方排障。',
  '',
].join('\r\n');

const FORBIDDEN_PATTERNS = [/config\.json$/i, /secrets\.enc$/i, /token_stats\.json$/i, /\.log$/i, /webview2/i, /checkpoints/i];

function zipDir(srcDir, zipPath) {
  if (fs.existsSync(zipPath)) fs.rmSync(zipPath, { force: true });
  execFileSync(
    'powershell',
    [
      '-NoProfile',
      '-Command',
      `Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::CreateFromDirectory('${srcDir}', '${zipPath}', [System.IO.Compression.CompressionLevel]::Optimal, $false, [System.Text.Encoding]::UTF8)`,
    ],
    { stdio: 'inherit' },
  );
}

function listZipEntries(zipPath) {
  const out = execFileSync(
    'powershell',
    [
      '-NoProfile',
      '-Command',
      `[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Add-Type -AssemblyName System.IO.Compression.FileSystem; $z = [System.IO.Compression.ZipFile]::OpenRead('${zipPath}'); try { $z.Entries | ForEach-Object { $_.FullName } } finally { $z.Dispose() }`,
    ],
  ).toString('utf8');
  return out.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
}

function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  hash.update(fs.readFileSync(filePath));
  return hash.digest('hex').toUpperCase();
}

function assertCleanZip(zipPath) {
  const entries = listZipEntries(zipPath);
  assert.ok(entries.some((e) => e.endsWith('LingoHub.exe')), `${zipPath} missing LingoHub.exe`);
  assert.ok(entries.some((e) => e.endsWith('portable.flag')), `${zipPath} missing portable.flag`);
  assert.ok(
    entries.every((e) => e.replace(/\\/g, '/').startsWith(`${APP_FOLDER_NAME}/`)),
    `${zipPath} must extract cleanly inside top-level ${APP_FOLDER_NAME}/ directory`,
  );
  for (const entry of entries) {
    for (const bad of FORBIDDEN_PATTERNS) {
      assert.ok(!bad.test(entry), `PRIVACY VIOLATION: forbidden entry '${entry}' found inside ${zipPath}`);
    }
  }
  return entries;
}

// 1. Build LITE clean portable zip (clean 智枢试验版/ root directory)
const liteStage = path.join(stageRoot, 'lite');
const liteAppDir = path.join(liteStage, APP_FOLDER_NAME);
fs.mkdirSync(liteAppDir, { recursive: true });
fs.copyFileSync(exePath, path.join(liteAppDir, 'LingoHub.exe'));
fs.writeFileSync(path.join(liteAppDir, 'portable.flag'), '');
fs.writeFileSync(path.join(liteAppDir, '使用说明.txt'), quickStartTxt, 'utf8');
const liteZipName = `智枢试验版-v${version}-Windows轻量精简版.zip`;
const liteZip = path.join(outDir, liteZipName);
zipDir(liteStage, liteZip);
const liteEntries = assertCleanZip(liteZip);

const sums = [`${sha256File(liteZip)}  ${liteZipName}`];
console.log(`PACKAGED LITE: ${liteZipName} (${(fs.statSync(liteZip).size / 1048576).toFixed(2)} MB, ${liteEntries.length} files)`);

// 2. Build FULL clean portable zip (with official cloudflared.exe if staged at release-dist/_cache/cloudflared.exe or release-portable/data/bin/cloudflared.exe)
const cfCandidates = [
  path.join(outDir, '_cache', 'cloudflared.exe'),
  path.join(root, 'release-portable', 'data', 'bin', 'cloudflared.exe'),
];
const cfBin = cfCandidates.find((p) => fs.existsSync(p) && fs.statSync(p).size > 5 * 1024 * 1024);
if (cfBin) {
  const fullStage = path.join(stageRoot, 'full');
  const fullAppDir = path.join(fullStage, APP_FOLDER_NAME);
  const fullBinDir = path.join(fullAppDir, 'data', 'bin');
  fs.mkdirSync(fullBinDir, { recursive: true });
  fs.copyFileSync(exePath, path.join(fullAppDir, 'LingoHub.exe'));
  fs.writeFileSync(path.join(fullAppDir, 'portable.flag'), '');
  fs.writeFileSync(path.join(fullAppDir, '使用说明.txt'), quickStartTxt, 'utf8');
  fs.copyFileSync(cfBin, path.join(fullBinDir, 'cloudflared.exe'));
  const fullZipName = `智枢试验版-v${version}-Windows开箱即用版.zip`;
  const fullZip = path.join(outDir, fullZipName);
  zipDir(fullStage, fullZip);
  const fullEntries = assertCleanZip(fullZip);
  assert.ok(fullEntries.some((e) => e.replace(/\\/g, '/').endsWith('data/bin/cloudflared.exe')), 'full zip missing cloudflared.exe');
  sums.push(`${sha256File(fullZip)}  ${fullZipName}`);
  console.log(`PACKAGED FULL: ${fullZipName} (${(fs.statSync(fullZip).size / 1048576).toFixed(2)} MB, ${fullEntries.length} files)`);
} else {
  console.log('SKIPPED FULL ZIP: no verified cloudflared.exe found in release-dist/_cache/ or release-portable/data/bin/');
}

fs.writeFileSync(path.join(outDir, 'SHA256SUMS.txt'), `\uFEFF${sums.join('\r\n')}\r\n`, 'utf8');
fs.rmSync(stageRoot, { recursive: true, force: true });
console.log('PACKAGE_RELEASE_OK');

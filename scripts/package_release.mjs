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
// Clean legacy LingoBall-v2 zip artifacts if present
for (const entry of fs.readdirSync(outDir)) {
  if (/^LingoBall-v2-.*\.zip$/i.test(entry)) {
    fs.rmSync(path.join(outDir, entry), { force: true });
  }
}

const quickStartTxt = [
  `智枢 LingoHub v${version}（Windows 64 位绿色便携版）`,
  '========================================',
  '',
  '【3 步上手】',
  '1. 将本压缩包完整解压到任意目录，双击 LingoHub.exe 启动。',
  '   * 若 Windows 弹出蓝框「Windows 已保护你的电脑」，因为开源软件未购买商业签名，',
  '     请点击左下角「更多信息」->「仍要运行」即可。',
  '2. 点击桌面悬浮球打开主面板 -> 点击「选目录」指定要开放给 AI 的项目文件夹 -> 点击「启动」。',
  '   * 新用户默认使用免注册 Cloudflare 通道，几秒变绿即可使用；如需固定域名可在右下角 ⚙ 设置切换 ngrok 或 Tailscale。',
  '3. 点击「复制」，将 MCP 地址粘贴到你的 AI 客户端（Muse / Claude / Cherry Studio / Cursor 等）即可。',
  '',
  '【关于绿色便携模式】',
  '- 同目录下的 portable.flag 表示绿色便携模式：所有配置、日志与凭证均保存在同级 data/ 目录中，',
  '  不写入系统目录，删除文件夹即可彻底清理。',
  '- 分享软件给他人时，请勿连同你自己运行后生成的 data/config.json 与 data/secrets.enc 一起打包。',
  '',
  '项目主页：https://github.com/ningmengningmeng233-sys/LingoBall-v2',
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
      `Compress-Archive -Path '${srcDir}\\*' -DestinationPath '${zipPath}' -CompressionLevel Optimal -Force`,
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
      `Add-Type -AssemblyName System.IO.Compression.FileSystem; [System.IO.Compression.ZipFile]::OpenRead('${zipPath}').Entries | ForEach-Object { $_.FullName }`,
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
    entries.every((e) => e.replace(/\\/g, '/').startsWith('LingoHub/')),
    `${zipPath} must extract cleanly inside top-level LingoHub/ directory`,
  );
  for (const entry of entries) {
    for (const bad of FORBIDDEN_PATTERNS) {
      assert.ok(!bad.test(entry), `PRIVACY VIOLATION: forbidden entry '${entry}' found inside ${zipPath}`);
    }
  }
  return entries;
}

// 1. Build LITE clean portable zip (clean LingoHub/ root directory)
const liteStage = path.join(stageRoot, 'lite');
const liteAppDir = path.join(liteStage, 'LingoHub');
fs.mkdirSync(liteAppDir, { recursive: true });
fs.copyFileSync(exePath, path.join(liteAppDir, 'LingoHub.exe'));
fs.writeFileSync(path.join(liteAppDir, 'portable.flag'), '');
fs.writeFileSync(path.join(liteAppDir, '使用说明.txt'), quickStartTxt, 'utf8');
const liteZipName = `LingoHub-v${version}-win-x64-portable-lite.zip`;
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
  const fullAppDir = path.join(fullStage, 'LingoHub');
  const fullBinDir = path.join(fullAppDir, 'data', 'bin');
  fs.mkdirSync(fullBinDir, { recursive: true });
  fs.copyFileSync(exePath, path.join(fullAppDir, 'LingoHub.exe'));
  fs.writeFileSync(path.join(fullAppDir, 'portable.flag'), '');
  fs.writeFileSync(path.join(fullAppDir, '使用说明.txt'), quickStartTxt, 'utf8');
  fs.copyFileSync(cfBin, path.join(fullBinDir, 'cloudflared.exe'));
  const fullZipName = `LingoHub-v${version}-win-x64-portable-full.zip`;
  const fullZip = path.join(outDir, fullZipName);
  zipDir(fullStage, fullZip);
  const fullEntries = assertCleanZip(fullZip);
  assert.ok(fullEntries.some((e) => e.replace(/\\/g, '/').endsWith('data/bin/cloudflared.exe')), 'full zip missing cloudflared.exe');
  sums.push(`${sha256File(fullZip)}  ${fullZipName}`);
  console.log(`PACKAGED FULL: ${fullZipName} (${(fs.statSync(fullZip).size / 1048576).toFixed(2)} MB, ${fullEntries.length} files)`);
} else {
  console.log('SKIPPED FULL ZIP: no verified cloudflared.exe found in release-dist/_cache/ or release-portable/data/bin/');
}

fs.writeFileSync(path.join(outDir, 'SHA256SUMS.txt'), `${sums.join('\n')}\n`, 'utf8');
fs.rmSync(stageRoot, { recursive: true, force: true });
console.log('PACKAGE_RELEASE_OK');

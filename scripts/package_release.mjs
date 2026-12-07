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
const MAX_LITE_ZIP_BYTES = 5 * 1024 * 1024; // 5,242,880 bytes
const TUTORIAL_SRC_DIR = path.join(root, 'docs', '新手教程');
const TUTORIAL_ALLOWED_EXTS = new Set(['.png', '.jpg', '.jpeg', '.webp', '.gif', '.bmp', '.svg', '.txt']);

const quickStartTxt = [
  `智枢 试验版（LingoHub v${version} · Windows 64 位绿色轻量便携版）`,
  '==============================================================',
  '',
  '【给新朋友的使用提示（收到压缩包后必看）】',
  '1. 请先把本压缩包「全部解压缩」到桌面或任意非系统盘文件夹（不要直接在压缩软件预览窗口里双击运行）。',
  '2. 打开解压后的「智枢试验版」文件夹，双击运行里面的 LingoHub.exe 即可，无需安装、无需额外配置运行库。',
  '   * 若 Windows 弹出蓝框「Windows 已保护你的电脑」，因为内部试验版未购买商业签名证书，',
  '     点击左下角「更多信息」->「仍要运行」即可。',
  '   * 极少数精简版 Windows 10 若提示缺少微软 WebView2 组件，按中文弹窗提示点「是」去官网安装一次即可。',
  '   * 如遇 360 / 火绒 / 腾讯电脑管家拦截，可在弹窗点「信任/放行」，或将「智枢试验版」文件夹加入信任区。',
  '',
  '【3 步上手核心功能】',
  '1. 启动后桌面会出现一个发光的「智枢悬浮球」，点击即可打开主面板。',
  '2. 点「选文件夹」挑选一个你想交给 AI 处理的「给 AI 的文件夹」（默认「改文件前先问我」，也可切到「只让 AI 看」）。',
  '3. 点「连接向导（云电脑 · 手机 · 软件）」->「让云电脑连上我电脑」：',
  '   * 可选「装 Tailscale（要注册，但最稳）」或「免注册线路（10 秒就通，偶尔会断）」，点「开始连接」等待变绿；',
  '   * 再点「一键复制连接地址给 Muse」（或主面板「复制」），把连接地址粘进 Muse 或其他云电脑软件即可！',
  '   * 更多图文说明见同文件夹下的 docs/新手教程/（含 3 步打开、连 Muse、看额度与花费、8 条自查表）。',
  '',
  '【安全、便携与排障说明】',
  '- 本软件为「智枢 试验版」内部受邀体验版，仅限受邀人员直接运行体验；',
  '- 已开启防调试、防拆包改造及核心资源完整性校验，严禁反编译、拆包修改、改名换壳或任何形式的二次开发与商业分发。',
  '- 同目录下的 portable.flag 代表绿色便携模式：所有配置、本地加密凭据与「后悔药」快照都存在同级 data 文件夹里，不写入系统注册表；不想用了直接删掉整个文件夹即可。',
  '- 切勿把你自己运行后生成的配置或加密凭据文件发给他人，以免个人配置与连接密码外泄。',
  '- 本机读取 DSH / Z Code 额度时，密钥仅在电脑内存里向官方余额接口查询，不上传不写日志。',
  '- 遇到连不上时，可先对照 docs/新手教程/4-连不上怎么办-8条自查表.txt，或在主面板「设置 -> 常规与快捷键 -> 运行日志（已脱敏）」点「复制脱敏诊断摘要」（会自动隐藏全部密码与密钥）发给提供方排障。',
  '',
].join('\r\n');

const FORBIDDEN_PATTERNS = [
  { name: 'path_traversal', re: /(?:^|[\\/])\.\.(?:[\\/]|$)/ },
  { name: 'absolute_path', re: /^(?:[\\/]|[A-Za-z]:)/ },
  { name: 'config.json', re: /(?:^|\/)config\.json(?:\.[^/]*)?$/i },
  { name: 'secrets.enc', re: /(?:^|\/)secrets\.enc(?:\.[^/]*)?$/i },
  { name: 'token_stats.json', re: /(?:^|\/)token_stats\.json(?:\.[^/]*)?$/i },
  { name: 'daily_spend.json', re: /(?:^|\/)daily_spend\.json(?:\.[^/]*)?$/i },
  { name: 'bridge_peers.json', re: /(?:^|\/)bridge_peers\.json(?:\.[^/]*)?$/i },
  { name: 'remote_config.json', re: /(?:^|\/)remote_config\.json(?:\.[^/]*)?$/i },
  { name: 'activities.jsonl', re: /(?:^|\/)activities\.jsonl(?:\.[^/]*)?$/i },
  { name: 'bg.webp', re: /(?:^|\/)bg\.webp(?:\.[^/]*)?$/i },
  { name: 'log_file', re: /\.log$/i },
  { name: 'bak_file', re: /\.bak(?:$|\/)/i },
  { name: 'key_file', re: /\.key$/i },
  { name: 'pem_file', re: /\.pem$/i },
  { name: 'checkpoints', re: /checkpoints/i },
  { name: 'webview2', re: /webview2/i },
];

function copyTutorials(destAppDir) {
  assert.ok(
    fs.existsSync(TUTORIAL_SRC_DIR) && fs.statSync(TUTORIAL_SRC_DIR).isDirectory(),
    `Missing required tutorials directory: ${TUTORIAL_SRC_DIR}`,
  );
  const destTutDir = path.join(destAppDir, 'docs', '新手教程');
  fs.mkdirSync(destTutDir, { recursive: true });

  const copied = [];
  function walkCopy(srcDir, relBase) {
    const entries = fs.readdirSync(srcDir, { withFileTypes: true });
    for (const ent of entries) {
      assert.ok(!ent.name.includes('..'), `Invalid tutorial entry name: ${ent.name}`);
      const srcPath = path.join(srcDir, ent.name);
      const relPath = relBase ? path.posix.join(relBase, ent.name) : ent.name;
      if (ent.isDirectory()) {
        fs.mkdirSync(path.join(destTutDir, relPath), { recursive: true });
        walkCopy(srcPath, relPath);
      } else if (ent.isFile()) {
        const ext = path.extname(ent.name).toLowerCase();
        assert.ok(
          TUTORIAL_ALLOWED_EXTS.has(ext),
          `Disallowed file extension in docs/新手教程/: '${relPath}' (only images and .txt are allowed)`,
        );
        assert.ok(fs.statSync(srcPath).size > 0, `Empty tutorial file not allowed: ${relPath}`);
        fs.copyFileSync(srcPath, path.join(destTutDir, relPath));
        copied.push(relPath);
      } else {
        throw new Error(`Unsupported special entry in docs/新手教程/: ${relPath}`);
      }
    }
  }

  walkCopy(TUTORIAL_SRC_DIR, '');
  assert.ok(copied.length > 0, `Tutorials directory is empty: ${TUTORIAL_SRC_DIR}`);
  return copied;
}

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

function assertCleanZip(zipPath, { allowCloudflaredBin = false } = {}) {
  const entries = listZipEntries(zipPath);
  const normEntries = entries.map((e) => e.replace(/\\/g, '/'));
  assert.ok(normEntries.some((e) => e.endsWith('LingoHub.exe')), `${zipPath} missing LingoHub.exe`);
  assert.ok(normEntries.some((e) => e.endsWith('portable.flag')), `${zipPath} missing portable.flag`);
  assert.ok(normEntries.some((e) => e.endsWith('使用说明.txt')), `${zipPath} missing 使用说明.txt`);
  assert.ok(
    normEntries.every((e) => e.startsWith(`${APP_FOLDER_NAME}/`)),
    `${zipPath} must extract cleanly inside top-level ${APP_FOLDER_NAME}/ directory`,
  );

  const tutorialEntries = normEntries.filter(
    (e) => e.startsWith(`${APP_FOLDER_NAME}/docs/新手教程/`) && !e.endsWith('/'),
  );
  assert.ok(tutorialEntries.length > 0, `${zipPath} missing docs/新手教程/ files`);
  for (const tEntry of tutorialEntries) {
    const ext = path.posix.extname(tEntry).toLowerCase();
    assert.ok(TUTORIAL_ALLOWED_EXTS.has(ext), `Disallowed tutorial entry inside ${zipPath}: ${tEntry}`);
  }

  const allowedFullDataSet = new Set([
    `${APP_FOLDER_NAME}/data/`,
    `${APP_FOLDER_NAME}/data/bin/`,
    `${APP_FOLDER_NAME}/data/bin/cloudflared.exe`,
  ]);

  for (let i = 0; i < entries.length; i += 1) {
    const rawEntry = entries[i];
    const normEntry = normEntries[i];
    for (const bad of FORBIDDEN_PATTERNS) {
      assert.ok(
        !bad.re.test(rawEntry) && !bad.re.test(normEntry),
        `PRIVACY VIOLATION (${bad.name}): forbidden entry '${rawEntry}' found inside ${zipPath}`,
      );
    }
    if (/(?:^|\/)data(?:\/|$)/i.test(normEntry)) {
      if (!(allowCloudflaredBin && allowedFullDataSet.has(normEntry.toLowerCase()))) {
        throw new Error(`PRIVACY VIOLATION (data_dir): forbidden data entry '${rawEntry}' found inside ${zipPath}`);
      }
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
const liteTutCopied = copyTutorials(liteAppDir);
const liteZipName = `智枢试验版-v${version}-Windows轻量精简版.zip`;
const liteZip = path.join(outDir, liteZipName);
zipDir(liteStage, liteZip);
const liteEntries = assertCleanZip(liteZip, { allowCloudflaredBin: false });
const liteZipBytes = fs.statSync(liteZip).size;
assert.ok(
  liteZipBytes > 0 && liteZipBytes <= MAX_LITE_ZIP_BYTES,
  `LITE ZIP SIZE VIOLATION: ${liteZipName} is ${liteZipBytes} bytes (> ${MAX_LITE_ZIP_BYTES} bytes / 5 MB limit)`,
);

const sums = [
  `${sha256File(exePath)}  LingoHub.exe`,
  `${sha256File(liteZip)}  ${liteZipName}`,
];
console.log(
  `PACKAGED LITE: ${liteZipName} (${liteZipBytes} bytes / ${(liteZipBytes / 1048576).toFixed(2)} MB, ${liteEntries.length} entries, ${liteTutCopied.length} tutorial files)`,
);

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
  copyTutorials(fullAppDir);
  fs.copyFileSync(cfBin, path.join(fullBinDir, 'cloudflared.exe'));
  const fullZipName = `智枢试验版-v${version}-Windows开箱即用版.zip`;
  const fullZip = path.join(outDir, fullZipName);
  zipDir(fullStage, fullZip);
  const fullEntries = assertCleanZip(fullZip, { allowCloudflaredBin: true });
  assert.ok(fullEntries.some((e) => e.replace(/\\/g, '/').endsWith('data/bin/cloudflared.exe')), 'full zip missing cloudflared.exe');
  sums.push(`${sha256File(fullZip)}  ${fullZipName}`);
  console.log(`PACKAGED FULL: ${fullZipName} (${(fs.statSync(fullZip).size / 1048576).toFixed(2)} MB, ${fullEntries.length} files)`);
} else {
  console.log('SKIPPED FULL ZIP: no verified cloudflared.exe found in release-dist/_cache/ or release-portable/data/bin/');
}

fs.writeFileSync(path.join(outDir, 'SHA256SUMS.txt'), `${sums.join('\r\n')}\r\n`, 'utf8');
fs.rmSync(stageRoot, { recursive: true, force: true });
console.log('PACKAGE_RELEASE_OK');

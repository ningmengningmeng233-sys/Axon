import { liteSizePolicy } from './lite_size_policy.mjs';
import { deepBinaryPrivacyScan } from './scan_binary_privacy.mjs';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

export const APP_FOLDER_NAME = '智枢';
export const EXT_FOLDER_NAME = '智枢-网页桥扩展';
export const MAX_LITE_ZIP_BYTES = 6 * 1024 * 1024; // 6,291,456 bytes (6 MiB, full-capability public portable)
const TUTORIAL_ALLOWED_EXTS = new Set(['.png', '.jpg', '.jpeg', '.webp', '.gif', '.bmp', '.svg', '.txt']);

export const FORBIDDEN_PATTERNS = [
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
  { name: 'e2e_test_hooks', re: /e2e-test-hooks/i },
  { name: 'wm_verify', re: /(?:^|\/)wm-verify(?:$|\/)/i },
  { name: 'gemini_db', re: /(?:^|\/)gemini\.db(?:\.[^/]*)?$/i },
  { name: 'webquota_usage.json', re: /(?:^|\/)webquota_usage\.json(?:\.[^/]*)?$/i },
  { name: 'agent_rules_draft.json', re: /(?:^|\/)agent_rules_draft\.json(?:\.[^/]*)?$/i },
  { name: 'agent_rules_backups', re: /(?:^|\/)agent_rules_backups(?:$|\/)/i },
  { name: 'agent_rules_tx', re: /(?:^|\/)agent_rules_tx(?:$|\/)/i },
  { name: 'multi_instances.json', re: /(?:^|\/)multi_instances\.json(?:\.[^/]*)?$/i },
  { name: '.axon-instance-owner.json', re: /(?:^|\/)\.axon-instance-owner\.json(?:\.[^/]*)?$/i },
  { name: 'prompts_dir', re: /(?:^|\/)prompts(?:\/|$)/i },
];

const EDITION_MARKER_HEAD = Buffer.from('AXON_BUILD', 'ascii');
const EDITION_MARKER_TAIL = Buffer.from('_EDITION=', 'ascii');
const EDITION_PREFIX = Buffer.concat([EDITION_MARKER_HEAD, EDITION_MARKER_TAIL]);
const EDITION_LITE_MARKER = Buffer.concat([EDITION_PREFIX, Buffer.from('lite\0', 'ascii')]);
const EDITION_FULL_MARKER = Buffer.concat([EDITION_PREFIX, Buffer.from('full\0', 'ascii')]);

/**
 * Zero-execution static scan of an Axon executable (or Buffer) for the embedded
 * `AXON_BUILD_EDITION=<lite|full>\0` marker defined in `src-tauri/src/updater/edition.rs`.
 * Returns `'lite'`, `'full'`, or `null` when missing or ambiguous (fail-closed).
 */
export function detectBinaryEdition(exePathOrBuffer, fsOps = fs) {
  let buf;
  if (Buffer.isBuffer(exePathOrBuffer) || exePathOrBuffer instanceof Uint8Array) {
    buf = Buffer.isBuffer(exePathOrBuffer)
      ? exePathOrBuffer
      : Buffer.from(exePathOrBuffer.buffer, exePathOrBuffer.byteOffset, exePathOrBuffer.byteLength);
  } else {
    buf = fsOps.readFileSync(exePathOrBuffer);
  }
  const hasLite = buf.includes(EDITION_LITE_MARKER);
  const hasFull = buf.includes(EDITION_FULL_MARKER);
  if (hasLite && !hasFull) return 'lite';
  if (hasFull && !hasLite) return 'full';
  return null;
}

export const LITE_ONLY_FORBIDDEN_PATTERNS = [
  { name: 'pinky_in_lite', re: /(?:^|\/)pinky(?:\.exe|ctl|$|\/)/i },
  { name: 'gemini_ext_in_lite', re: /(?:gemini-extension|智枢-网页桥扩展|智枢-Gemini网页伴侣扩展|axon-web-bridge|lingohub-gemini|bridge_overlay\.js|manifest\.(?:chromium|firefox)\.json)/i },
  { name: 'react_in_lite', re: /(?:^|\/)react(?:-dom)?(?:\.min|\.production)?\.js$/i },
  { name: 'webp_encoder_in_lite', re: /(?:cwebp|dwebp|libwebp|webp[-_]?enc)/i },
  { name: 'gemini_web2api_go_in_lite', re: /(?:^|\/)gemini-web2api-go(?:\.exe|$|\/)/i },
  { name: 'vendor_webquota_in_lite', re: /(?:^|\/)vendor\/webquota(?:$|\/)/i },
  { name: 'runtime_python_in_lite', re: /(?:^|\/)runtime\/python(?:$|\/)/i },
  { name: 'experiments_fusion_in_lite', re: /(?:^|\/)experiments\/fusion(?:$|\/)/i },
  { name: 'cage_trust_in_lite', re: /cage_trust/i },
];

export function isLegacyReleaseArtifact(entryName) {
  return /^(LingoBall-v2-.*|LingoHub-.*|智枢试验版-.*|智枢-v.*-Windows.*|智枢-网页桥扩展|智枢-Gemini网页伴侣扩展)\.(zip|zip\.sha256)$/i.test(entryName);
}

function buildDynamicRemapFlags(root) {
  const candidates = [
    [root, '/s'],
    [path.dirname(root), '/w'],
    [path.join(root, 'src-tauri'), '/st'],
    [os.homedir(), '/h'],
    [os.tmpdir(), '/t'],
    [process.env.CARGO_HOME || path.join(os.homedir(), '.cargo'), '/c'],
    [process.env.RUSTUP_HOME || path.join(os.homedir(), '.rustup'), '/r'],
    [process.env.CARGO_TARGET_DIR || path.join(root, 'src-tauri', 'target'), '/tgt'],
    [process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local'), '/la'],
    [process.env.APPDATA || path.join(os.homedir(), 'AppData', 'Roaming'), '/ad'],
    [root.replace(/\\/g, '/'), '/s'],
    [os.homedir().replace(/\\/g, '/'), '/h'],
  ];

  const seen = new Set();
  const flags = [];
  for (const [srcRaw, dst] of candidates) {
    if (!srcRaw) continue;
    const src = srcRaw.trim();
    if (!src || seen.has(src)) continue;
    seen.add(src);
    flags.push(`--remap-path-prefix=${src}=${dst}`);
    if (flags.length >= 10) break;
  }
  return flags;
}

function countRemapPrefixes(rustflags) {
  const matches = String(rustflags || '').match(/--remap-path-prefix=\S+/g);
  return matches ? matches.length : 0;
}

function getCliArgValue(flag, argv = process.argv) {
  const idx = argv.indexOf(flag);
  if (idx >= 0 && idx + 1 < argv.length) {
    return argv[idx + 1];
  }
  const prefix = `${flag}=`;
  const eqArg = argv.find((a) => a.startsWith(prefix));
  return eqArg ? eqArg.slice(prefix.length) : null;
}

export function sha256File(filePath, fsOps = fs) {
  const hash = crypto.createHash('sha256');
  hash.update(fsOps.readFileSync(filePath));
  return hash.digest('hex').toUpperCase();
}

export function writePerArtifactSha256(filePath, { finalName = path.basename(filePath), fsOps = fs } = {}) {
  const digest = sha256File(filePath, fsOps);
  const line = `${digest}  ${finalName}`;
  fsOps.writeFileSync(`${filePath}.sha256`, `${line}\r\n`, 'utf8');
  return line;
}

export function createStagingDir(outDir, fsOps = fs) {
  fsOps.mkdirSync(outDir, { recursive: true });
  const suffix = `${process.pid}-${Date.now()}-${crypto.randomBytes(4).toString('hex')}`;
  const stagingDir = path.join(outDir, `_staging-${suffix}`);
  const workDir = path.join(stagingDir, 'work');
  const artifactsDir = path.join(stagingDir, 'artifacts');
  fsOps.mkdirSync(workDir, { recursive: true });
  fsOps.mkdirSync(artifactsDir, { recursive: true });
  return { stagingDir, workDir, artifactsDir };
}

export function promoteStagedBatch({ outDir, stagingDir, artifactNames, sumsContent, fsOps = fs }) {
  const artifactsDir = path.join(stagingDir, 'artifacts');
  const backupDir = path.join(stagingDir, '_backup');
  fsOps.mkdirSync(backupDir, { recursive: true });

  const stagedSumsPath = path.join(artifactsDir, 'SHA256SUMS.txt');
  fsOps.writeFileSync(stagedSumsPath, sumsContent, 'utf8');

  // Promote all .zip and .zip.sha256 first, then SHA256SUMS.txt last as the batch commit marker.
  const filesToPromote = [...artifactNames, 'SHA256SUMS.txt'];
  const promoted = [];
  const backedUp = [];

  try {
    for (const name of filesToPromote) {
      const src = path.join(artifactsDir, name);
      const dest = path.join(outDir, name);
      if (fsOps.existsSync(dest)) {
        const backupPath = path.join(backupDir, name);
        fsOps.renameSync(dest, backupPath);
        backedUp.push({ dest, backupPath });
      }
      fsOps.renameSync(src, dest);
      promoted.push({ dest });
    }
  } catch (err) {
    for (let i = promoted.length - 1; i >= 0; i -= 1) {
      try {
        fsOps.rmSync(promoted[i].dest, { force: true });
      } catch {
        // Best-effort cleanup of partially promoted file before restoring backups.
      }
    }
    const restoreErrors = [];
    for (let i = backedUp.length - 1; i >= 0; i -= 1) {
      try {
        if (fsOps.existsSync(backedUp[i].backupPath)) {
          fsOps.renameSync(backedUp[i].backupPath, backedUp[i].dest);
        }
      } catch (restoreErr) {
        restoreErrors.push(`${path.basename(backedUp[i].dest)}: ${restoreErr?.message || String(restoreErr)}`);
      }
    }
    if (restoreErrors.length > 0) {
      if (err && typeof err === 'object') {
        err.backupPreserved = true;
        err.message = `${err.message || String(err)} (rollback restore failed, backups preserved in ${backupDir}: ${restoreErrors.join('; ')})`;
      }
    }
    throw err;
  }

  // Clean superseded legacy/older zip & sha256 artifacts ONLY after the new batch is fully promoted.
  const keepSet = new Set(filesToPromote.map((n) => n.toLowerCase()));
  for (const entry of fsOps.readdirSync(outDir)) {
    if (isLegacyReleaseArtifact(entry) && !keepSet.has(entry.toLowerCase())) {
      fsOps.rmSync(path.join(outDir, entry), { force: true });
    }
  }
}

export function packageStagedBatch({
  outDir,
  exePath = null,
  liteExePath = null,
  fullExePath = null,
  version,
  gitCommit = 'unknown',
  releasePlatform = 'win-x64',
  litePolicy,
  buildLiteZip = null,
  buildExtZip = null,
  buildFullZip = null,
  assertCleanZipFn,
  verifyExtZipFn = null,
  verifyFullZipFn = null,
  writeShaFn = writePerArtifactSha256,
  fsOps = fs,
  logger = console,
}) {
  const isSplitEdition = Boolean(liteExePath || fullExePath);
  if (isSplitEdition) {
    assert.ok(liteExePath && fullExePath, 'Split-edition packaging requires both liteExePath and fullExePath');
    const liteDetected = detectBinaryEdition(liteExePath, fsOps);
    assert.equal(
      liteDetected,
      'lite',
      `EDITION MISMATCH: lite binary (${path.basename(liteExePath)}) expected AXON_BUILD_EDITION=lite marker, detected ${String(liteDetected)}`,
    );
    const fullDetected = detectBinaryEdition(fullExePath, fsOps);
    assert.equal(
      fullDetected,
      'full',
      `EDITION MISMATCH: full binary (${path.basename(fullExePath)}) expected AXON_BUILD_EDITION=full marker, detected ${String(fullDetected)}`,
    );
  } else {
    assert.ok(exePath, 'Single-EXE packaging requires exePath');
  }
  assert.ok(buildLiteZip || buildFullZip, 'Packaging requires at least buildLiteZip or buildFullZip');

  const effectiveLiteExe = isSplitEdition ? liteExePath : exePath;
  const effectiveFullExe = isSplitEdition ? fullExePath : exePath;

  const { stagingDir, workDir, artifactsDir } = createStagingDir(outDir, fsOps);
  const artifactNames = [];
  let preserveStagingForBackup = false;

  try {
    const sums = isSplitEdition
      ? [
          `${sha256File(effectiveLiteExe, fsOps)}  Axon-lite.exe`,
          `${sha256File(effectiveFullExe, fsOps)}  Axon-full.exe`,
        ]
      : [`${sha256File(exePath, fsOps)}  Axon.exe`];

    // 1. Optional LITE ZIP inside same-volume staging dir (only when explicitly requested)
    let liteZipName = null;
    let liteZipBytes = 0;
    if (buildLiteZip) {
      liteZipName = `智枢-v${version}-Windows轻量精简版.zip`;
      const liteZip = path.join(artifactsDir, liteZipName);
      const liteMeta = buildLiteZip({ workDir, zipPath: liteZip, zipName: liteZipName, exePath: effectiveLiteExe }) || {};
      const liteEntries = assertCleanZipFn(liteZip, { allowCloudflaredBin: false, allowExtensionDir: false });
      liteZipBytes = fsOps.statSync(liteZip).size;
      assert.ok(
        litePolicy.accepts(liteZipBytes),
        `LITE ZIP SIZE VIOLATION: ${liteZipName} is ${liteZipBytes} bytes (valid range 1..${MAX_LITE_ZIP_BYTES} bytes / 6 MiB limit)`,
      );
      const liteShaLine = writeShaFn === writePerArtifactSha256
        ? writePerArtifactSha256(liteZip)
        : writeShaFn(liteZip, { finalName: liteZipName, fsOps });
      sums.push(liteShaLine);
      artifactNames.push(liteZipName, `${liteZipName}.sha256`);
      logger.log(
        `PACKAGED LITE: ${liteZipName} (v${version}, commit=${gitCommit}, platform=${releasePlatform}, ${liteZipBytes} bytes / ${(liteZipBytes / 1048576).toFixed(3)} MiB [${litePolicy.privateOverride ? 'private override' : 'limit ' + MAX_LITE_ZIP_BYTES + ' B'}], ${liteEntries.length} entries, ${(liteMeta.tutorialCount ?? 0)} tutorial files)`,
      );
    }

    // 2. Optional standalone Web Bridge extension ZIP inside staging dir
    let extZipName = null;
    if (buildExtZip) {
      extZipName = `${EXT_FOLDER_NAME}.zip`;
      const extZip = path.join(artifactsDir, extZipName);
      buildExtZip({ workDir, zipPath: extZip, zipName: extZipName });
      const extEntries = verifyExtZipFn ? verifyExtZipFn(extZip, extZipName) : [];
      const extShaLine = writeShaFn === writePerArtifactSha256
        ? writePerArtifactSha256(extZip)
        : writeShaFn(extZip, { finalName: extZipName, fsOps });
      sums.push(extShaLine);
      artifactNames.push(extZipName, `${extZipName}.sha256`);
      const extZipBytes = fsOps.statSync(extZip).size;
      logger.log(
        `PACKAGED EXT: ${extZipName} (v${version}, commit=${gitCommit}, platform=${releasePlatform}, ${extZipBytes} bytes / ${(extZipBytes / 1024).toFixed(1)} KiB, ${extEntries.length} entries)`,
      );
    }

    // 3. Unified FULL all-in-one portable ZIP inside staging dir
    let fullZipName = null;
    let fullZipBytes = 0;
    if (buildFullZip) {
      fullZipName = `智枢-v${version}-Windows开箱即用版.zip`;
      const fullZip = path.join(artifactsDir, fullZipName);
      const fullMeta = buildFullZip({ workDir, zipPath: fullZip, zipName: fullZipName, exePath: effectiveFullExe }) || {};
      const fullEntries = verifyFullZipFn
        ? verifyFullZipFn(fullZip, fullZipName, fullMeta)
        : assertCleanZipFn(fullZip, { allowCloudflaredBin: true, allowExtensionDir: true });
      const fullShaLine = writeShaFn === writePerArtifactSha256
        ? writePerArtifactSha256(fullZip)
        : writeShaFn(fullZip, { finalName: fullZipName, fsOps });
      sums.push(fullShaLine);
      artifactNames.push(fullZipName, `${fullZipName}.sha256`);
      fullZipBytes = fsOps.statSync(fullZip).size;
      logger.log(
        `PACKAGED FULL: ${fullZipName} (v${version}, commit=${gitCommit}, platform=${releasePlatform}, ${fullZipBytes} bytes / ${(fullZipBytes / 1048576).toFixed(3)} MiB, ${fullEntries.length} files, webquota_bin=${Boolean(fullMeta.hasWebquotaBin)})`,
      );
    }

    const sumsContent = `${sums.join('\r\n')}\r\n`;
    promoteStagedBatch({
      outDir,
      stagingDir,
      artifactNames,
      sumsContent,
      fsOps,
    });

    return {
      liteZipName,
      liteZipBytes,
      extZipName,
      fullZipName,
      fullZipBytes,
      splitEdition: isSplitEdition,
      artifactNames,
      sums,
    };
  } catch (err) {
    if (err && typeof err === 'object' && err.backupPreserved) {
      preserveStagingForBackup = true;
    }
    throw err;
  } finally {
    if (!preserveStagingForBackup) {
      try {
        fsOps.rmSync(stagingDir, { recursive: true, force: true });
      } catch {
        // Ignore staging cleanup error so original exception is not masked.
      }
    }
  }
}

function copyDirRecursive(srcDir, dstDir) {
  fs.mkdirSync(dstDir, { recursive: true });
  for (const ent of fs.readdirSync(srcDir, { withFileTypes: true })) {
    const src = path.join(srcDir, ent.name);
    const dst = path.join(dstDir, ent.name);
    if (ent.isDirectory()) copyDirRecursive(src, dst);
    else if (ent.isFile()) fs.copyFileSync(src, dst);
  }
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

export function assertEntriesClean(entries, zipPath, { allowCloudflaredBin = false, allowExtensionDir = false } = {}) {
  const normEntries = entries.map((e) => e.replace(/\\/g, '/'));
  assert.ok(normEntries.some((e) => e.endsWith('Axon.exe')), `${zipPath} missing Axon.exe`);
  assert.ok(normEntries.some((e) => e.endsWith('portable.flag')), `${zipPath} missing portable.flag`);
  assert.ok(normEntries.some((e) => e.endsWith('使用说明.txt')), `${zipPath} missing 使用说明.txt`);
  assert.ok(normEntries.some((e) => e.endsWith('THIRD_PARTY_NOTICES.md')), `${zipPath} missing THIRD_PARTY_NOTICES.md`);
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
    if (!allowExtensionDir) {
      for (const bad of LITE_ONLY_FORBIDDEN_PATTERNS) {
        assert.ok(
          !bad.re.test(rawEntry) && !bad.re.test(normEntry),
          `LITE BOUNDARY VIOLATION (${bad.name}): '${rawEntry}' must not be bundled in ${zipPath}`,
        );
      }
    }
    if (/(?:^|\/)data(?:\/|$)/i.test(normEntry)) {
      if (!(allowCloudflaredBin && allowedFullDataSet.has(normEntry.toLowerCase()))) {
        throw new Error(`PRIVACY VIOLATION (data_dir): forbidden data entry '${rawEntry}' found inside ${zipPath}`);
      }
    }
  }
  return entries;
}

function assertCleanZip(zipPath, opts = {}) {
  return assertEntriesClean(listZipEntries(zipPath), zipPath, opts);
}

function runCli() {
  const root = process.cwd();
  const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const version = process.env.RELEASE_VERSION || (pkg.version && pkg.version !== '2.0.0' ? pkg.version : '2.2.0');
  const releasePlatform = 'win-x64';
  const gitCommit = (() => {
    try {
      return execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: root }).toString('utf8').trim() || 'unknown';
    } catch {
      return 'unknown';
    }
  })();

  if (process.argv.includes('--print-rustflags')) {
    console.log(buildDynamicRemapFlags(root).join(' '));
    process.exit(0);
  }

  const requireRemap = process.argv.includes('--require-remap');
  const currentRustflags = process.env.RUSTFLAGS || '';
  if (requireRemap || currentRustflags.trim().length > 0) {
    const remapCount = countRemapPrefixes(currentRustflags);
    assert.ok(
      remapCount >= 10,
      `RUSTFLAGS must include at least 10 --remap-path-prefix flags (found ${remapCount}). Run "node scripts/package_release.mjs --print-rustflags" to generate dynamically from current environment.`,
    );
  }

  const liteExeOverride = getCliArgValue('--lite-exe');
  const fullExeOverride = getCliArgValue('--full-exe');
  const isSplitEdition = Boolean(liteExeOverride || fullExeOverride);
  if (isSplitEdition) {
    assert.ok(
      liteExeOverride && fullExeOverride,
      'Split-edition packaging requires BOTH --lite-exe <path> and --full-exe <path>',
    );
  }
  const exeOverride = getCliArgValue('--exe');
  const expectedEdition = getCliArgValue('--expected-edition');
  const withLite = process.argv.includes('--with-lite');
  const forceFullOnly = process.argv.includes('--full-only');
  let detectedSingleEdition = null;

  const exePath = isSplitEdition
    ? null
    : exeOverride
      ? path.resolve(root, exeOverride)
      : path.join(root, 'release-portable', 'Axon.exe');
  const liteExePath = isSplitEdition ? path.resolve(root, liteExeOverride) : null;
  const fullExePath = isSplitEdition ? path.resolve(root, fullExeOverride) : null;

  if (isSplitEdition) {
    assert.ok(fs.existsSync(liteExePath), `Missing built lite binary at ${liteExePath}`);
    assert.ok(fs.existsSync(fullExePath), `Missing built full binary at ${fullExePath}`);
    const liteDetected = detectBinaryEdition(liteExePath);
    assert.equal(
      liteDetected,
      'lite',
      `EDITION MISMATCH: --lite-exe (${liteExePath}) must contain AXON_BUILD_EDITION=lite marker (got ${String(liteDetected)})`,
    );
    const fullDetected = detectBinaryEdition(fullExePath);
    assert.equal(
      fullDetected,
      'full',
      `EDITION MISMATCH: --full-exe (${fullExePath}) must contain AXON_BUILD_EDITION=full marker (got ${String(fullDetected)})`,
    );
  } else {
    assert.ok(fs.existsSync(exePath), `Missing built binary at ${exePath}`);
    detectedSingleEdition = detectBinaryEdition(exePath);
    assert.ok(
      detectedSingleEdition === 'lite' || detectedSingleEdition === 'full',
      `EDITION MARKER MISSING/AMBIGUOUS: ${exePath} must contain exactly one AXON_BUILD_EDITION=<lite|full> marker (got ${String(detectedSingleEdition)})`,
    );
    if (expectedEdition) {
      assert.equal(
        detectedSingleEdition,
        expectedEdition,
        `EDITION MISMATCH: ${exePath} detected "${detectedSingleEdition}", expected "${expectedEdition}"`,
      );
    }
  }

  const litePolicy = liteSizePolicy(process.argv, process.env, MAX_LITE_ZIP_BYTES);
  const { publicDistAudit } = litePolicy;

  if (isSplitEdition) {
    deepBinaryPrivacyScan(liteExePath, [], {
      includePublicDistRules: publicDistAudit,
      workspaceRoot: root,
    });
    deepBinaryPrivacyScan(fullExePath, [], {
      includePublicDistRules: publicDistAudit,
      workspaceRoot: root,
    });
  } else {
    deepBinaryPrivacyScan(exePath, [], {
      includePublicDistRules: publicDistAudit,
      workspaceRoot: root,
    });
  }

  const thirdPartyPath = path.join(root, 'THIRD_PARTY_NOTICES.md');
  assert.ok(fs.existsSync(thirdPartyPath), `Missing required ${thirdPartyPath}`);
  const thirdPartyText = fs.readFileSync(thirdPartyPath, 'utf8');
  assert.ok(
    /MIT License/.test(thirdPartyText)
      && /0kzh\/glisse/.test(thirdPartyText)
      && /Sword-New-New\/Gemini-Bridge/.test(thirdPartyText)
      && /zexadev\/gemini-web2api-go/.test(thirdPartyText)
      && /Seokwoooo\/lucian-uxui-prompt/.test(thirdPartyText),
    'THIRD_PARTY_NOTICES.md must preserve MIT license notices for 0kzh/glisse, Sword-New-New/Gemini-Bridge, zexadev/gemini-web2api-go, and Seokwoooo/lucian-uxui-prompt',
  );

  const outDirOverride = getCliArgValue('--out-dir');
  const outDir = outDirOverride ? path.resolve(root, outDirOverride) : path.join(root, 'release-dist');
  fs.mkdirSync(outDir, { recursive: true });

  const TUTORIAL_SRC_DIR = path.join(root, 'docs', '新手教程');

  const quickStartTxt = [
    `智枢（Axon v${version} · Windows 64 位绿色完整开箱即用版）`,
    '====================================================================',
    '',
    '【给新朋友的使用提示（收到压缩包后必看）】',
    '1. 请先把本压缩包「全部解压缩」到桌面或任意非系统盘文件夹（不要直接在压缩软件预览窗口里双击运行）。',
    '2. 打开解压后的「智枢」文件夹，双击运行里面的 Axon.exe 即可，无需安装、无需额外配置运行库。',
    '   * 若 Windows 弹出蓝框「Windows 已保护你的电脑」，因为软件暂未购买商业签名证书，',
    '     点击左下角「更多信息」->「仍要运行」即可。',
    '   * 极少数精简版 Windows 10 若提示缺少微软 WebView2 组件，按中文弹窗提示点「是」去官网安装一次即可。',
    '   * 如遇 360 / 火绒 / 腾讯电脑管家或 Windows 安全中心拦截，可在弹窗/保护历史记录点「允许/信任」，或将「智枢」文件夹加入信任区。',
    '',
    '【3 步上手核心功能】',
    '1. 启动后桌面会出现一颗 2 倍超采样清透液态玻璃「智枢悬浮球」，点击即可打开主面板（支持 6 套灵珠皮肤与原生缩放）。',
    '2. 点「选文件夹」挑选一个你想交给 AI 处理的文件夹（默认「写入前确认」，也可切到「仅只读」或按需开启「自动批准写入」/「全自动模式」）。',
    '   * 遇到删除或执行命令时，确认窗提供三按钮减负操作（「拒绝」「始终允许此文件夹 / 允许同类命令」「仅本次允许」），45 秒内点允许同轮直出结果。',
    '   * 想随时暂停全部远程连接，点击主面板或菜单里的「断开」（提示「立刻断开云端连接」），恢复点「已断开 · 点此恢复」。',
    '3. 点「连接向导」或「工具箱」即可一键使用全套完整功能：',
    '   * 连 Muse 云电脑：已内置免注册穿透组件（10 秒就通），也支持 Tailscale 固定地址；',
    '   * 把 Muse 接进微信：向导内一键复制话术给 Muse，并附带「出门 6 项防卡自检」（含插电不休眠检测）；',
    '   * 连 Gemini 网页版 / 官方桌面端：同文件夹下已内置「智枢-网页桥扩展」（含 chromium / firefox），无需单独下载；',
    '   * 规则中心 & 16 款 AI 客户端多开管理器：统一管理各客户端规则文件（30 份历史快照回滚）与多账号隔离防串号；',
    '   * 更多图文说明见同文件夹下的 docs/新手教程/（含 3 步打开、连 Muse/微信/Gemini/Pinky、看额度与花费、8 条自查表）。',
    '',
    '【安全、便携与排障说明】',
    '- 本软件为「智枢（Axon）」桌面发行版，请勿反编译、拆包修改、改名换壳或任何形式的二次开发与商业分发；',
    '- 已开启防调试、防拆包改造及核心资源完整性校验，严禁反编译、拆包修改、改名换壳或任何形式的二次开发与商业分发。',
    '- 同目录下的 portable.flag 代表绿色便携模式：所有配置、本地加密凭据与「变更历史与撤回」快照都存在同级 data 文件夹里，不写入系统注册表；不想用了直接删掉整个文件夹即可。',
    '- 切勿把你自己运行后生成的配置或加密凭据文件发给他人，以免个人配置与连接密码外泄。',
    '- 本机读取 DSH / Z Code / Pinky 密钥仅在本机加密存储与本地调用，不上传无关第三方、不写日志。',
    '- 遇到连不上时，可先对照 docs/新手教程/4-连不上怎么办-8条自查表.txt，或在主面板「设置 -> 常规与快捷键 -> 运行日志（已脱敏）」点「复制脱敏诊断摘要」（会自动隐藏全部密码与密钥）发给提供方排障。',
    '',
  ].join('\r\n');

  function copyTutorials(destAppDir, { includeImages = true } = {}) {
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
          walkCopy(srcPath, relPath);
        } else if (ent.isFile()) {
          const ext = path.extname(ent.name).toLowerCase();
          assert.ok(
            TUTORIAL_ALLOWED_EXTS.has(ext),
            `Disallowed file extension in docs/新手教程/: '${relPath}' (only images and .txt are allowed)`,
          );
          assert.ok(fs.statSync(srcPath).size > 0, `Empty tutorial file not allowed: ${relPath}`);
          if (!includeImages && ext !== '.txt') {
            continue;
          }
          const outPath = path.join(destTutDir, relPath);
          fs.mkdirSync(path.dirname(outPath), { recursive: true });
          fs.copyFileSync(srcPath, outPath);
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

  // 0. Build standalone Web Bridge extension (Chromium + Firefox, NEVER inside lite ZIP)
  const extBuildScript = path.join(root, 'gemini-extension', 'build.mjs');
  assert.ok(fs.existsSync(extBuildScript), `Missing Gemini extension build script: ${extBuildScript}`);
  execFileSync(process.execPath, [extBuildScript], { cwd: root, stdio: 'inherit' });
  const extChromiumDir = path.join(root, 'gemini-extension', 'dist', 'chromium');
  const extFirefoxDir = path.join(root, 'gemini-extension', 'dist', 'firefox');
  assert.ok(fs.existsSync(path.join(extChromiumDir, 'manifest.json')), 'Missing built gemini-extension/dist/chromium/manifest.json');
  assert.ok(fs.existsSync(path.join(extFirefoxDir, 'manifest.json')), 'Missing built gemini-extension/dist/firefox/manifest.json');

  function stageGeminiExtensionFolder(destParentDir) {
    const destExtDir = path.join(destParentDir, EXT_FOLDER_NAME);
    copyDirRecursive(extChromiumDir, path.join(destExtDir, 'chromium'));
    copyDirRecursive(extFirefoxDir, path.join(destExtDir, 'firefox'));
    fs.copyFileSync(thirdPartyPath, path.join(destExtDir, 'THIRD_PARTY_NOTICES.md'));
    const extReadme = [
      `智枢 · 网页桥扩展（v${version} · 已内置于完整开箱包）`,
      '====================================================',
      '',
      '本扩展已随智枢完整开箱即用版一起内置，免装 Python，支持 Chrome / Edge / Brave（chromium 目录）与 Firefox（firefox 目录）。',
      '',
      '【安装步骤】',
      '1. 打开浏览器扩展管理页面（Chrome: chrome://extensions / Edge: edge://extensions），开启右上角「开发者模式」。',
      '2. 点击「加载已解压的扩展程序」，选择本文件夹内的 chromium 目录（Firefox 用户可在 about:debugging 加载 firefox/manifest.json）。',
      '3. 复制浏览器显示的 32 位扩展 ID，打开智枢主面板「连接向导 -> Gemini 网页版 / 官方桌面端」，粘贴扩展 ID 点「一键注册本机通信」。',
      '4. 打开 gemini.google.com 即可在右上角使用灵动岛与页内审批卡片；可在智枢内随时停用专属网址，不影响 Muse 等其他工具。',
      '',
    ].join('\r\n');
    fs.writeFileSync(path.join(destExtDir, '扩展安装说明.txt'), extReadme, 'utf8');
    return destExtDir;
  }

  const cfCandidates = [
    path.join(outDir, '_cache', 'cloudflared.exe'),
    path.join(root, 'release-portable', 'data', 'bin', 'cloudflared.exe'),
  ];
  const cfBin = cfCandidates.find((p) => fs.existsSync(p) && fs.statSync(p).size > 5 * 1024 * 1024);
  const wqCandidates = [
    path.join(outDir, '_cache', 'gemini-web2api-go.exe'),
    path.join(root, 'release-portable', 'bin', 'gemini-web2api-go.exe'),
  ];
  const wqBin = wqCandidates.find((p) => fs.existsSync(p) && fs.statSync(p).size > 5 * 1024 * 1024);

  const singleFullMode =
    !isSplitEdition && !withLite && (forceFullOnly || detectedSingleEdition === 'full');
  const shouldBuildLiteAndExt = isSplitEdition || !singleFullMode;
  const shouldBuildFullZip = Boolean(singleFullMode || cfBin || isSplitEdition);
  if (!shouldBuildFullZip) {
    console.log('SKIPPED FULL ZIP: no verified cloudflared.exe found in release-dist/_cache/ or release-portable/data/bin/');
  } else if (!cfBin && (singleFullMode || isSplitEdition)) {
    console.log('INFO: building unified FULL ZIP without cached cloudflared.exe (will download on demand)');
  }

  packageStagedBatch({
    outDir,
    exePath,
    liteExePath,
    fullExePath,
    version,
    gitCommit,
    releasePlatform,
    litePolicy,
    buildLiteZip: shouldBuildLiteAndExt
      ? ({ workDir, zipPath, exePath: liteBin }) => {
          const liteStage = path.join(workDir, 'lite');
          const liteAppDir = path.join(liteStage, APP_FOLDER_NAME);
          fs.mkdirSync(liteAppDir, { recursive: true });
          fs.copyFileSync(liteBin, path.join(liteAppDir, 'Axon.exe'));
          fs.writeFileSync(path.join(liteAppDir, 'portable.flag'), '');
          fs.writeFileSync(path.join(liteAppDir, '使用说明.txt'), quickStartTxt, 'utf8');
          fs.copyFileSync(thirdPartyPath, path.join(liteAppDir, 'THIRD_PARTY_NOTICES.md'));
          const liteTutCopied = copyTutorials(liteAppDir, { includeImages: false });
          zipDir(liteStage, zipPath);
          return { tutorialCount: liteTutCopied.length };
        }
      : null,
    buildExtZip: shouldBuildLiteAndExt
      ? ({ workDir, zipPath }) => {
          const extStage = path.join(workDir, 'ext');
          stageGeminiExtensionFolder(extStage);
          zipDir(extStage, zipPath);
        }
      : null,
    buildFullZip: shouldBuildFullZip
      ? ({ workDir, zipPath, exePath: fullBin }) => {
          const fullStage = path.join(workDir, 'full');
          const fullAppDir = path.join(fullStage, APP_FOLDER_NAME);
          fs.mkdirSync(fullAppDir, { recursive: true });
          fs.copyFileSync(fullBin, path.join(fullAppDir, 'Axon.exe'));
          fs.writeFileSync(path.join(fullAppDir, 'portable.flag'), '');
          fs.writeFileSync(path.join(fullAppDir, '使用说明.txt'), quickStartTxt, 'utf8');
          fs.copyFileSync(thirdPartyPath, path.join(fullAppDir, 'THIRD_PARTY_NOTICES.md'));
          copyTutorials(fullAppDir, { includeImages: true });
          stageGeminiExtensionFolder(fullAppDir);
          if (cfBin) {
            const fullBinDir = path.join(fullAppDir, 'data', 'bin');
            fs.mkdirSync(fullBinDir, { recursive: true });
            fs.copyFileSync(cfBin, path.join(fullBinDir, 'cloudflared.exe'));
          }
          if (wqBin) {
            const appBinDir = path.join(fullAppDir, 'bin');
            fs.mkdirSync(appBinDir, { recursive: true });
            fs.copyFileSync(wqBin, path.join(appBinDir, 'gemini-web2api-go.exe'));
          }
          zipDir(fullStage, zipPath);
          return { hasWebquotaBin: Boolean(wqBin), hasCloudflared: Boolean(cfBin) };
        }
      : null,
    assertCleanZipFn: assertCleanZip,
    verifyExtZipFn: shouldBuildLiteAndExt
      ? (extZip, extZipName) => {
          const extEntries = listZipEntries(extZip).map((e) => e.replace(/\\/g, '/'));
          assert.ok(extEntries.some((e) => e.endsWith(`${EXT_FOLDER_NAME}/chromium/manifest.json`)), `${extZipName} missing chromium/manifest.json`);
          assert.ok(extEntries.some((e) => e.endsWith(`${EXT_FOLDER_NAME}/firefox/manifest.json`)), `${extZipName} missing firefox/manifest.json`);
          assert.ok(extEntries.some((e) => e.endsWith(`${EXT_FOLDER_NAME}/THIRD_PARTY_NOTICES.md`)), `${extZipName} missing THIRD_PARTY_NOTICES.md`);
          for (const entry of extEntries) {
            for (const bad of FORBIDDEN_PATTERNS) {
              assert.ok(!bad.re.test(entry), `PRIVACY VIOLATION (${bad.name}) inside ${extZipName}: ${entry}`);
            }
          }
          return extEntries;
        }
      : null,
    verifyFullZipFn: (fullZip) => {
      const fullEntries = assertCleanZip(fullZip, { allowCloudflaredBin: true, allowExtensionDir: true });
      if (cfBin) {
        assert.ok(fullEntries.some((e) => e.replace(/\\/g, '/').endsWith('data/bin/cloudflared.exe')), 'full zip missing cloudflared.exe');
      }
      if (wqBin) {
        assert.ok(fullEntries.some((e) => e.replace(/\\/g, '/').endsWith('bin/gemini-web2api-go.exe')), 'full zip missing bin/gemini-web2api-go.exe');
      }
      assert.ok(
        fullEntries.some((e) => e.replace(/\\/g, '/').endsWith(`${EXT_FOLDER_NAME}/chromium/manifest.json`)),
        'full zip missing 智枢-网页桥扩展/chromium/manifest.json',
      );
      assert.ok(
        fullEntries.some((e) => e.replace(/\\/g, '/').endsWith(`${EXT_FOLDER_NAME}/firefox/manifest.json`)),
        'full zip missing 智枢-网页桥扩展/firefox/manifest.json',
      );
      assert.ok(
        fullEntries.some((e) => e.replace(/\\/g, '/').startsWith(`${APP_FOLDER_NAME}/docs/新手教程/`) && /\.webp$/i.test(e)),
        'full zip missing .webp tutorial screenshots in docs/新手教程/',
      );
      return fullEntries;
    },
  });

  console.log(`PACKAGE_RELEASE_OK (v${version}, commit=${gitCommit}, platform=${releasePlatform})`);
}

const isDirectRun = Boolean(process.argv[1]) && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectRun) {
  runCli();
}

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyVersionSsot } from './check_version_ssot.mjs';

const requiredPublicBuildArgsRe = /--config src-tauri\/tauri\.public\.conf\.json(?:\s+--no-bundle)?(?:\s+--target\s+\S+)?\s+--\s+(?:--locked\s+)?--no-default-features\s+--features\s+"?custom-protocol,fusion-b04,fusion-p1,private-ext,agent-rules,multi-instance"?(?:\s+-j\s+\d+)?/;
const tauriBuildCmdRe = /(?:npx|pnpm\s+exec)\s+tauri\s+build/;

function extractTauriPublicBuildSignature(cmdLine, label) {
  const cfgMatch = cmdLine.match(/--config\s+(\S+)/);
  const cargoSplit = cmdLine.split(/\s+--\s+/);
  assert.ok(cfgMatch && cargoSplit.length === 2, `${label} must specify --config <path> and "-- <cargo-args>" (got: ${cmdLine})`);
  const cargoPart = cargoSplit[1].trim();
  const featMatch = cargoPart.match(/--features\s+"?([^"\s]+)"?/);
  const jobsMatch = cargoPart.match(/(?:^|\s)-j\s+(\d+)(?:\s|$)/);
  return {
    config: cfgMatch[1],
    locked: /(?:^|\s)--locked(?:\s|$)/.test(cargoPart),
    noDefaultFeatures: /(?:^|\s)--no-default-features(?:\s|$)/.test(cargoPart),
    features: featMatch ? featMatch[1] : '',
    jobs: jobsMatch ? jobsMatch[1] : '',
  };
}

export function verifyWorkflowContracts({ wf, macWf }) {
  assert.match(wf, /windows-latest/);
  assert.match(wf, /aarch64-apple-darwin/);
  assert.match(wf, /x86_64-apple-darwin/);
  assert.match(wf, /secrets\.TAURI_SIGNING_PRIVATE_KEY/);
  assert.doesNotMatch(wf, /PRIVATE KEY-----/);
  assert.doesNotMatch(wf, /personal-gateways/, 'release.yml must not enable or reference personal-gateways');
  assert.match(wf, /pnpm install --frozen-lockfile/, 'release.yml must install dependencies via pnpm install --frozen-lockfile');
  assert.doesNotMatch(wf, /npm ci\s*\|\|\s*npm install/, 'release.yml must not retain silent npm fallback installation');
  assert.doesNotMatch(wf, /npm install\s+--no-save/, 'release.yml must not perform secondary --no-save Tauri CLI installation');

  const releaseMatrixArgs = [...wf.matchAll(/^\s*args:\s*"([^"]+)"\s*$/gm)].map((m) => m[1]);
  assert.equal(
    releaseMatrixArgs.length,
    3,
    `release.yml matrix must define exactly 3 target args entries (got ${releaseMatrixArgs.length})`,
  );
  for (const argLine of releaseMatrixArgs) {
    assert.match(
      argLine,
      requiredPublicBuildArgsRe,
      `release.yml matrix args must pass tauri.public.conf.json + --no-default-features + full public features (got: ${argLine})`,
    );
  }
  assert.match(wf, /VITE_PUBLIC_DIST:\s*"?1"?/, 'release.yml must set VITE_PUBLIC_DIST: "1" for public frontend build');
  assert.match(wf, /--dir=dist-public\s+--channel=public/, 'release.yml must audit dist-public with --channel=public');
  assert.doesNotMatch(wf, /720\s*KiB/i, 'release.yml must not retain outdated 720 KiB budget text');

  // Verify release.yml step contracts: `shell: bash` on every `run:`, `TAURI_CONFIG -> ../dist-public` on `cargo test` step, and no redundant `TAURI_CONFIG` on tauri build/action steps
  const releaseSteps = wf.split(/^\s*-\s+name:/m).slice(1);
  assert.ok(releaseSteps.length >= 6, `expected >= 6 steps in release.yml (got ${releaseSteps.length})`);
  let sawReleaseCargoTestStep = false;
  for (const stepBlock of releaseSteps) {
    const stepTitle = stepBlock.split(/\r?\n/)[0].trim();
    if (/^\s*run:/m.test(stepBlock)) {
      assert.match(
        stepBlock,
        /^\s*shell:\s*bash\s*$/m,
        `release.yml run step "${stepTitle}" must explicitly set "shell: bash"`,
      );
    }
    if (/^\s*cargo test\b/m.test(stepBlock)) {
      sawReleaseCargoTestStep = true;
      assert.match(
        stepBlock,
        /TAURI_CONFIG:.*\.\.\/dist-public/,
        `release.yml cargo test step "${stepTitle}" must set TAURI_CONFIG pointing to ../dist-public for fresh CI checkouts`,
      );
    }
    if (tauriBuildCmdRe.test(stepBlock) || /tauri-apps\/tauri-action/.test(stepBlock)) {
      assert.doesNotMatch(
        stepBlock,
        /TAURI_CONFIG:/,
        `release.yml build/upload step "${stepTitle}" must rely on --config src-tauri/tauri.public.conf.json without redundant TAURI_CONFIG`,
      );
    }
  }
  assert.ok(sawReleaseCargoTestStep, 'release.yml must include a cargo test step');

  // Verify Windows OOM / pagefile guard (-j 2) on all cargo test invocations in release.yml
  const cargoTestLines = [...wf.matchAll(/^\s*cargo test\b.*$/gm)].map((m) => m[0].trim());
  assert.ok(cargoTestLines.length >= 2, `release.yml must run both default and public-feature cargo test suites (got ${cargoTestLines.length})`);
  for (const line of cargoTestLines) {
    assert.match(line, /\bcargo test\s+-j\s+2\b/, `release.yml cargo test must limit concurrency with "-j 2" (got: ${line})`);
  }

  // Verify binary build + scan_binary_privacy.mjs strictly precedes tauri-apps/tauri-action upload, and build signature matches matrix.args
  const preUploadScanIdx = wf.indexOf('scripts/scan_binary_privacy.mjs');
  const tauriActionIdx = wf.indexOf('tauri-apps/tauri-action');
  assert.ok(preUploadScanIdx > 0, 'release.yml must invoke scripts/scan_binary_privacy.mjs');
  assert.match(
    wf,
    /scripts\/scan_binary_privacy\.mjs\s+"src-tauri\/target\/\$\{\{\s*matrix\.target\s*\}\}\/release\/Axon\$\{BIN_EXT\}"/,
    'release.yml must scan Axon binary with scripts/scan_binary_privacy.mjs',
  );
  assert.ok(tauriActionIdx > 0, 'release.yml must invoke tauri-apps/tauri-action');
  assert.ok(
    preUploadScanIdx < tauriActionIdx && wf.lastIndexOf('scan_binary_privacy.mjs') < tauriActionIdx,
    'release.yml must run scripts/scan_binary_privacy.mjs strictly BEFORE tauri-apps/tauri-action uploads artifacts',
  );
  const preUploadBuildMatch = wf
    .slice(0, tauriActionIdx)
    .match(/^\s*((?:npx|pnpm\s+exec)\s+tauri\s+build[^\n]*--no-bundle[^\n]*)$/m);
  assert.ok(
    preUploadBuildMatch,
    'release.yml must pre-build unbundled public binary before running scan_binary_privacy.mjs and tauri-action',
  );
  const preUploadSig = extractTauriPublicBuildSignature(preUploadBuildMatch[1], 'release.yml pre-upload tauri build');
  assert.deepEqual(
    {
      config: preUploadSig.config,
      noDefaultFeatures: preUploadSig.noDefaultFeatures,
      features: preUploadSig.features,
    },
    {
      config: 'src-tauri/tauri.public.conf.json',
      noDefaultFeatures: true,
      features: 'custom-protocol,fusion-b04,fusion-p1,private-ext,agent-rules,multi-instance',
    },
    'release.yml pre-upload tauri build must use public config, --no-default-features, and exact public features',
  );
  for (const argLine of releaseMatrixArgs) {
    const matrixSig = extractTauriPublicBuildSignature(argLine, 'release.yml matrix.args');
    assert.deepEqual(
      matrixSig,
      preUploadSig,
      `release.yml matrix.args (${argLine}) must exactly match pre-upload tauri build flags (${preUploadBuildMatch[1].trim()}) so Cargo cache and audited binary stay 1:1`,
    );
  }

  assert.doesNotMatch(macWf, /personal-gateways/, 'build-mac.yml must not enable or reference personal-gateways');
  assert.match(macWf, /pnpm install --frozen-lockfile/, 'build-mac.yml must install dependencies via pnpm install --frozen-lockfile');
  assert.doesNotMatch(macWf, /npm ci\s*\|\|\s*npm install/, 'build-mac.yml must not retain silent npm fallback installation');
  assert.doesNotMatch(macWf, /npm install\s+--no-save/, 'build-mac.yml must not perform secondary --no-save Tauri CLI installation');
  const macSteps = macWf.split(/^\s*-\s+name:/m).slice(1);
  let sawMacCargoTestStep = false;
  for (const stepBlock of macSteps) {
    const stepTitle = stepBlock.split(/\r?\n/)[0].trim();
    if (/^\s*cargo test\b/m.test(stepBlock)) {
      sawMacCargoTestStep = true;
      assert.match(
        stepBlock,
        /TAURI_CONFIG:.*\.\.\/dist-public/,
        `build-mac.yml cargo test step "${stepTitle}" must set TAURI_CONFIG pointing to ../dist-public for fresh CI checkouts`,
      );
    }
    if (tauriBuildCmdRe.test(stepBlock)) {
      assert.doesNotMatch(
        stepBlock,
        /TAURI_CONFIG:/,
        `build-mac.yml build step "${stepTitle}" must rely on --config src-tauri/tauri.public.conf.json without redundant TAURI_CONFIG`,
      );
    }
  }
  assert.ok(sawMacCargoTestStep, 'build-mac.yml must include a cargo test step');
  assert.match(
    macWf,
    /(?:npx|pnpm\s+exec)\s+tauri\s+build[^\n]*--config src-tauri\/tauri\.public\.conf\.json\s+--\s+--no-default-features\s+--features\s+"?custom-protocol,fusion-b04,fusion-p1,private-ext,agent-rules,multi-instance"?/,
    'build-mac.yml tauri build must pass tauri.public.conf.json + --no-default-features + full public features',
  );
  assert.match(macWf, /VITE_PUBLIC_DIST:\s*"?1"?/, 'build-mac.yml must set VITE_PUBLIC_DIST: "1" for public frontend build');
  assert.match(macWf, /--dir=dist-public\s+--channel=public/, 'build-mac.yml must audit dist-public with --channel=public');
  assert.match(macWf, /check_version_ssot\.mjs/, 'build-mac.yml must run check_version_ssot.mjs');
  assert.match(macWf, /build_overlay\.mjs\s+--check/, 'build-mac.yml must run build_overlay.mjs --check');
}

function runBundleCheck() {
const root = process.cwd();

function getCliArgValue(flag) {
  const idx = process.argv.indexOf(flag);
  if (idx >= 0 && idx + 1 < process.argv.length) {
    return process.argv[idx + 1];
  }
  const prefix = `${flag}=`;
  const eqArg = process.argv.find((a) => a.startsWith(prefix));
  return eqArg ? eqArg.slice(prefix.length) : null;
}

const isPublicEnv = process.env.VITE_PUBLIC_DIST === '1' || process.env.VITE_PUBLIC_DIST === 'true';
const distDirRel = getCliArgValue('--dir') || (isPublicEnv ? 'dist-public' : 'dist');
const distDir = path.resolve(root, distDirRel);
const inferredChannel = path.basename(distDir) === 'dist-public' || isPublicEnv ? 'public' : 'private';
const expectedChannel = (getCliArgValue('--channel') || inferredChannel).trim();
assert.ok(
  expectedChannel === 'private' || expectedChannel === 'public',
  `--channel must be "private" or "public" (got "${expectedChannel}")`,
);

const reportOverride = getCliArgValue('--report');
const reportPath = reportOverride
  ? path.resolve(root, reportOverride)
  : path.join(root, 'release-dist', `ASSET_REPORT.${expectedChannel}.json`);
const relReportToDist = path.relative(distDir, reportPath);
assert.ok(
  relReportToDist.startsWith('..') || path.isAbsolute(relReportToDist),
  `ASSET_REPORT path must be outside ${distDirRel}/ (got ${reportPath})`,
);

const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

// 1. Version SSOT check
const skipSsot = process.argv.includes('--skip-ssot');
if (!skipSsot) {
  const ssot = verifyVersionSsot(root);
  assert.ok(
    ssot.ok,
    `version SSOT check failed:\n  - ${ssot.errors.join('\n  - ')}`,
  );
}

// 2. Release workflow, SSOT binary privacy scanner & updater pubkey checks
const privacyScannerPath = path.join(root, 'scripts/scan_binary_privacy.mjs');
assert.ok(fs.existsSync(privacyScannerPath), 'missing SSOT binary privacy scanner scripts/scan_binary_privacy.mjs');

const pubConf = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri/tauri.public.conf.json'), 'utf8'));
assert.equal(
  pubConf?.build?.frontendDist,
  '../dist-public',
  'src-tauri/tauri.public.conf.json must set build.frontendDist = "../dist-public"',
);
assert.equal(
  pubConf?.build?.beforeBuildCommand,
  '',
  'src-tauri/tauri.public.conf.json must set build.beforeBuildCommand = "" to prevent clobbering audited dist-public/',
);

const wf = fs.readFileSync(path.join(root, '.github/workflows/release.yml'), 'utf8');
const macWf = fs.readFileSync(path.join(root, '.github/workflows/build-mac.yml'), 'utf8');
verifyWorkflowContracts({ wf, macWf });

const conf = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri/tauri.conf.json'), 'utf8'));
if (conf?.plugins?.updater) {
  const pubkey = conf.plugins.updater.pubkey ?? '';
  assert.match(pubkey, /^RW[A-Za-z0-9+/]{40,}={0,2}$/, 'valid minisign base64 Ed25519 pubkey required');
}

// 3. Frontend dist size & asset report collection
assert.ok(fs.existsSync(distDir), `frontend build directory not found: ${distDir}`);

function collectDirAssets(dir, baseDir, acc = []) {
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      collectDirAssets(p, baseDir, acc);
    } else {
      acc.push({
        path: path.relative(baseDir, p).replace(/\\/g, '/'),
        bytes: fs.statSync(p).size,
      });
    }
  }
  return acc;
}

const assets = collectDirAssets(distDir, distDir).sort((a, b) => a.path.localeCompare(b.path));
const LAZY_LOCALE_CHUNK_RE = /^a\/i18n-[^/]+\.js$/;
const lazyLocaleAssets = assets.filter((item) => LAZY_LOCALE_CHUNK_RE.test(item.path));
const coreAssets = assets.filter((item) => !LAZY_LOCALE_CHUNK_RE.test(item.path));
const distBytes = coreAssets.reduce((sum, item) => sum + item.bytes, 0);
const lazyLocaleBytes = lazyLocaleAssets.reduce((sum, item) => sum + item.bytes, 0);
const totalWithLazyLocalesBytes = distBytes + lazyLocaleBytes;
const BUDGET_BYTES = 1228800; // 1200 KiB core zh-CN bundle (v2.5.0)
const LAZY_LOCALE_BUDGET_BYTES = 184320; // 180 KiB lazy locale pack budget (v2.5.0)
assert.ok(
  distBytes <= BUDGET_BYTES,
  `frontend core zh-CN bundle in ${distDirRel}/ (excluding lazy a/i18n-*.js) must be <= 1200 KiB [1228800 B] (got ${distBytes} bytes)`,
);
assert.ok(
  lazyLocaleAssets.some((item) => item.path === 'a/i18n-en.js'),
  `frontend ${distDirRel}/ must emit dedicated lazy English chunk a/i18n-en.js`,
);
assert.ok(
  lazyLocaleBytes <= LAZY_LOCALE_BUDGET_BYTES,
  `frontend lazy locale pack(s) in ${distDirRel}/a/i18n-*.js must be <= 180 KiB [184320 B] (got ${lazyLocaleBytes} bytes)`,
);

const staticI18nEnImportRe = /\bimport\s+(?:[^'"]*?\s+from\s+)?["']\.\/i18n-en\.js["']|\bexport\s+[^'"]*?\s+from\s+["']\.\/i18n-en\.js["']/;
for (const coreJsRel of ['a/main.js', 'a/s-core.js', 'a/dashboard.js', 'a/approve.js', 'a/ball.js', 'a/ballMenu.js', 'a/edgeDock.js']) {
  const coreJsPath = path.join(distDir, coreJsRel);
  if (!fs.existsSync(coreJsPath)) continue;
  const coreJsTxt = fs.readFileSync(coreJsPath, 'utf8');
  assert.doesNotMatch(
    coreJsTxt,
    staticI18nEnImportRe,
    `${distDirRel}/${coreJsRel} must NOT statically import ./i18n-en.js (must remain lazy dynamic import only)`,
  );
}
for (const entryHtmlRel of ['index.html', 'dashboard.html', 'approve.html', 'ball.html', 'ball-menu.html', 'edge-dock.html']) {
  const entryHtmlPath = path.join(distDir, entryHtmlRel);
  if (!fs.existsSync(entryHtmlPath)) continue;
  const entryHtmlTxt = fs.readFileSync(entryHtmlPath, 'utf8');
  assert.ok(
    !entryHtmlTxt.includes('i18n-en.js'),
    `${distDirRel}/${entryHtmlRel} must NOT preload or statically reference i18n-en.js`,
  );
}

// 4. Verify embedded channel.json matches expected channel & package.json version
const channelJsonPath = path.join(distDir, 'channel.json');
assert.ok(fs.existsSync(channelJsonPath), `missing ${distDirRel}/channel.json`);
const channelManifest = JSON.parse(fs.readFileSync(channelJsonPath, 'utf8'));
assert.equal(
  channelManifest.channel,
  expectedChannel,
  `${distDirRel}/channel.json channel mismatch: expected "${expectedChannel}", got "${channelManifest.channel}"`,
);
assert.equal(
  channelManifest.version,
  pkg.version,
  `${distDirRel}/channel.json version mismatch: expected "${pkg.version}", got "${channelManifest.version}"`,
);
if (channelManifest.edition !== undefined) {
  assert.ok(
    channelManifest.edition === 'lite' || channelManifest.edition === 'full',
    `${distDirRel}/channel.json edition must be "lite" or "full" (got "${channelManifest.edition}")`,
  );
  if (process.env.VITE_AXON_EDITION) {
    assert.equal(
      channelManifest.edition,
      process.env.VITE_AXON_EDITION.trim().toLowerCase(),
      `${distDirRel}/channel.json edition mismatch against VITE_AXON_EDITION`,
    );
  }
}
if (channelManifest.featAgentRules !== undefined) {
  assert.equal(typeof channelManifest.featAgentRules, 'boolean', `${distDirRel}/channel.json featAgentRules must be boolean`);
  if (process.env.VITE_FEAT_RULES !== undefined) {
    const expectedRules = process.env.VITE_FEAT_RULES === '1' || process.env.VITE_FEAT_RULES === 'true';
    assert.equal(channelManifest.featAgentRules, expectedRules, `${distDirRel}/channel.json featAgentRules mismatch against VITE_FEAT_RULES`);
  }
}
if (channelManifest.featMultiInstance !== undefined) {
  assert.equal(typeof channelManifest.featMultiInstance, 'boolean', `${distDirRel}/channel.json featMultiInstance must be boolean`);
  if (process.env.VITE_FEAT_MULTI_INSTANCE !== undefined) {
    const expectedMulti = process.env.VITE_FEAT_MULTI_INSTANCE === '1' || process.env.VITE_FEAT_MULTI_INSTANCE === 'true';
    assert.equal(channelManifest.featMultiInstance, expectedMulti, `${distDirRel}/channel.json featMultiInstance mismatch against VITE_FEAT_MULTI_INSTANCE`);
  }
}

// 5. Scan helper
function scanFiles(dir, exts) {
  const out = [];
  if (!fs.existsSync(dir)) return out;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    if (ent.name === 'node_modules' || ent.name === 'dist' || ent.name === 'dist-public' || ent.name === 'target') continue;
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) out.push(...scanFiles(p, exts));
    else if (exts.some((ext) => ent.name.endsWith(ext))) out.push(p);
  }
  return out;
}

// 6. Brand & integrity.rs anchor checks
const brandAnchors = [
  ['index.html', '<title>智枢</title>'],
  ['dashboard.html', '<title>智枢 · 使用仪表板</title>'],
  ['ball.html', '<title>智枢 · 悬浮球</title>'],
  ['src/shared/brand_guard.ts', '智枢完整性校验失败'],
];
for (const [rel, anchor] of brandAnchors) {
  const txt = fs.readFileSync(path.join(root, rel), 'utf8');
  assert.ok(txt.includes(anchor), `missing brand integrity anchor "${anchor}" in ${rel}`);
}

const integrityRs = fs.readFileSync(path.join(root, 'src-tauri/src/integrity.rs'), 'utf8');
const rustAnchors = [...integrityRs.matchAll(/\("([^"]+)",\s*unmask_anchor\(&xor_anchor!\("([^"]+)"\)\)\)/g)];
assert.ok(rustAnchors.length >= 4, `expected >= 4 embedded integrity anchors in integrity.rs, got ${rustAnchors.length}`);
for (const [, distRel, anchor] of rustAnchors) {
  const builtPath = path.join(distDir, distRel);
  assert.ok(fs.existsSync(builtPath), `integrity.rs requires missing asset: ${distDirRel}/${distRel}`);
  const builtTxt = fs.readFileSync(builtPath, 'utf8');
  assert.ok(builtTxt.includes(anchor), `integrity.rs anchor "${anchor}" missing in ${distDirRel}/${distRel}`);
}

assert.ok(
  !fs.existsSync(path.join(root, 'tools', 'wm-verify')),
  'removed tools/wm-verify directory must not exist',
);

const forbiddenTerm = '\u6c34\u5370';
const forbiddenMarkers = [forbiddenTerm, 'wm-verify', 'lh-surface-grain', 'lingohub.wm.d', 'axon.wm.d'];
const publicForbiddenPrivateTokens = [
  'hark-gateway',
  'cmdc-pak',
  'cmdc-pool',
  'c1-proxy',
  'magpie-codex',
  'StarTokenC1Connect',
];
const distFiles = scanFiles(distDir, ['.html', '.js', '.css']);
assert.ok(distFiles.length > 0, `${distDirRel}/ must contain built frontend assets`);
for (const file of distFiles) {
  const rel = path.relative(distDir, file).replace(/\\/g, '/');
  assert.doesNotMatch(
    rel,
    /(?:^|\/)(?:vendor\/webquota|runtime\/python|experiments\/fusion)(?:$|\/)/i,
    `forbidden fusion boundary asset leaked into ${distDirRel}/: ${rel}`,
  );
  const txt = fs.readFileSync(file, 'utf8');
  if (file.endsWith('.css')) {
    assert.doesNotMatch(
      txt,
      /rgba?\(\s*var\(--[a-z0-9-]+\)\s*\//i,
      `invalid CSS Color 4 slash syntax with comma-separated --*-rgb var in ${file}`,
    );
  }
  for (const marker of forbiddenMarkers) {
    assert.ok(!txt.includes(marker), `forbidden marker "${marker}" leaked into ${file}`);
  }
  if (expectedChannel === 'public' && (file.endsWith('.js') || file.endsWith('.html'))) {
    const lowerTxt = txt.toLowerCase();
    for (const token of publicForbiddenPrivateTokens) {
      assert.ok(
        !lowerTxt.includes(token.toLowerCase()),
        `private token "${token}" leaked into public bundle ${distDirRel}/${rel}`,
      );
    }
  }
}

// 7. Packaging script boundary & SSOT binary privacy scanner reuse guards
const winPkgScript = fs.readFileSync(path.join(root, 'scripts/package_release.mjs'), 'utf8');
const macPkgScript = fs.readFileSync(path.join(root, 'scripts/package_release_mac.sh'), 'utf8');
const relPubScript = fs.readFileSync(path.join(root, 'scripts/release_public.mjs'), 'utf8');
assert.match(
  relPubScript,
  /from\s+['"]\.\/scan_binary_privacy\.mjs['"]/,
  'scripts/release_public.mjs must import binary privacy scanner from ./scan_binary_privacy.mjs',
);
assert.doesNotMatch(
  relPubScript,
  /function\s+deepBinaryPrivacyScan\b/,
  'scripts/release_public.mjs must not define an inline deepBinaryPrivacyScan implementation',
);
assert.match(
  macPkgScript,
  /scripts\/scan_binary_privacy\.mjs/,
  'scripts/package_release_mac.sh must invoke scripts/scan_binary_privacy.mjs',
);
assert.doesNotMatch(
  macPkgScript,
  /strings\s+-a[^\n]*\|\s*grep|PRIVACY_PATTERN=/,
  'scripts/package_release_mac.sh must not use inline strings -a | grep or PRIVACY_PATTERN binary scanning',
);
for (const token of ['vendor/webquota', 'runtime/python', 'experiments/fusion', 'cage_trust']) {
  const tokenRe = new RegExp(token.replace('/', '\\\\?/'));
  assert.match(winPkgScript, tokenRe, `package_release.mjs must forbid ${token} in lite bundle`);
  assert.match(macPkgScript, tokenRe, `package_release_mac.sh must forbid ${token} in lite bundle`);
}

// 8. Source HTML/TS/CSS checks
const htmlEntryFiles = ['index.html', 'dashboard.html', 'approve.html', 'ball.html', 'ball-menu.html', 'edge-dock.html']
  .map((rel) => path.join(root, rel))
  .filter((p) => fs.existsSync(p));
const nonTestSrcFiles = scanFiles(path.join(root, 'src'), ['.ts', '.css']).filter((f) => !f.endsWith('.test.ts'));
for (const file of [...htmlEntryFiles, ...nonTestSrcFiles]) {
  const txt = fs.readFileSync(file, 'utf8');
  if (file.endsWith('.css')) {
    assert.doesNotMatch(
      txt,
      /rgba?\(\s*var\(--[a-z0-9-]+\)\s*\//i,
      `invalid CSS Color 4 slash syntax with comma-separated --*-rgb var in ${file}`,
    );
  }
  for (const marker of forbiddenMarkers) {
    assert.ok(!txt.includes(marker), `forbidden marker "${marker}" found in ${file}`);
  }
}

// 9. Zero TODO/FIXME/unimplemented! in production code
const codeFiles = [
  ...scanFiles(path.join(root, 'src'), ['.ts', '.css']),
  ...scanFiles(path.join(root, 'src-tauri/src'), ['.rs']),
  ...scanFiles(path.join(root, 'src-tauri/crates'), ['.rs']),
];
for (const file of codeFiles) {
  const txt = fs.readFileSync(file, 'utf8');
  assert.doesNotMatch(txt, /\/\/\s*(TODO|FIXME)\b|unimplemented!\(\)/, `placeholder found in ${file}`);
}

// 10. docs/fusion/*.md local absolute path hygiene gate
const fusionDocsDir = path.join(root, 'docs', 'fusion');
const fusionDocs = scanFiles(fusionDocsDir, ['.md']);
const forbiddenLocalPathRe = /(?:F:[\\/]+AI\b|C:[\\/]+Users[\\/])/i;
for (const docFile of fusionDocs) {
  const txt = fs.readFileSync(docFile, 'utf8');
  const m = txt.match(forbiddenLocalPathRe);
  assert.ok(
    !m,
    `forbidden local absolute path "${m?.[0]}" found in ${path.relative(root, docFile).replace(/\\/g, '/')}`,
  );
}

// 11. Emit ASSET_REPORT.json (outside dist/ so it never inflates embedded bundle)
const assetReport = {
  channel: expectedChannel,
  edition: channelManifest.edition ?? null,
  featAgentRules: channelManifest.featAgentRules ?? null,
  featMultiInstance: channelManifest.featMultiInstance ?? null,
  version: pkg.version,
  distDir: path.relative(root, distDir).replace(/\\/g, '/'),
  coreBytes: distBytes,
  coreBudgetBytes: BUDGET_BYTES,
  coreMarginBytes: BUDGET_BYTES - distBytes,
  lazyLocaleBytes,
  lazyLocaleBudgetBytes: LAZY_LOCALE_BUDGET_BYTES,
  lazyLocaleMarginBytes: LAZY_LOCALE_BUDGET_BYTES - lazyLocaleBytes,
  lazyLocaleFiles: lazyLocaleAssets,
  totalBytes: distBytes,
  totalWithLazyLocalesBytes,
  budgetBytes: BUDGET_BYTES,
  marginBytes: BUDGET_BYTES - distBytes,
  fileCount: assets.length,
  files: assets,
  generatedAt: new Date().toISOString(),
};
fs.mkdirSync(path.dirname(reportPath), { recursive: true });
fs.writeFileSync(reportPath, `${JSON.stringify(assetReport, null, 2)}\n`, 'utf8');

console.log(
  `check_release_bundle OK: channel=${expectedChannel}, dir=${distDirRel}, core=${distBytes} bytes (${(distBytes / 1024).toFixed(2)} KiB <= 1200 KiB [1228800 B]), lazyLocales=${lazyLocaleBytes} bytes (${(lazyLocaleBytes / 1024).toFixed(2)} KiB <= 180 KiB [184320 B]), distFiles=${distFiles.length}, docsChecked=${fusionDocs.length}, scanned=${codeFiles.length} files, report=${path.relative(root, reportPath).replace(/\\/g, '/')}`,
);
}

const isDirectRun = Boolean(process.argv[1]) && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectRun) {
  runBundleCheck();
}

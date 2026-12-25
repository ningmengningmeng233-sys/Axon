import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { verifyVersionSsot } from './check_version_ssot.mjs';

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
  : path.join(root, 'release-dist', 'ASSET_REPORT.json');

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

// 2. Release workflow & updater pubkey checks
const wf = fs.readFileSync(path.join(root, '.github/workflows/release.yml'), 'utf8');
assert.match(wf, /windows-latest/);
assert.match(wf, /aarch64-apple-darwin/);
assert.match(wf, /x86_64-apple-darwin/);
assert.match(wf, /secrets\.TAURI_SIGNING_PRIVATE_KEY/);
assert.doesNotMatch(wf, /PRIVATE KEY-----/);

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
const distBytes = assets.reduce((sum, item) => sum + item.bytes, 0);
const BUDGET_BYTES = 860160; // 840 KiB
assert.ok(
  distBytes <= BUDGET_BYTES,
  `frontend ${distDirRel}/ must be <= 840 KiB (got ${distBytes} bytes)`,
);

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
  ['index.html', '智枢 · 试验版'],
  ['dashboard.html', '<title>智枢 试验版 · 使用仪表板</title>'],
  ['ball.html', '<title>智枢 试验版 · 悬浮球</title>'],
  ['src/shared/brand_guard.ts', '智枢 试验版完整性校验失败'],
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
const forbiddenMarkers = [forbiddenTerm, 'wm-verify', 'lh-surface-grain', 'lingohub.wm.d'];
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

// 7. Packaging script boundary guards
const winPkgScript = fs.readFileSync(path.join(root, 'scripts/package_release.mjs'), 'utf8');
const macPkgScript = fs.readFileSync(path.join(root, 'scripts/package_release_mac.sh'), 'utf8');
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
  version: pkg.version,
  distDir: path.relative(root, distDir).replace(/\\/g, '/'),
  totalBytes: distBytes,
  budgetBytes: BUDGET_BYTES,
  marginBytes: BUDGET_BYTES - distBytes,
  fileCount: assets.length,
  files: assets,
  generatedAt: new Date().toISOString(),
};
fs.mkdirSync(path.dirname(reportPath), { recursive: true });
fs.writeFileSync(reportPath, `${JSON.stringify(assetReport, null, 2)}\n`, 'utf8');

console.log(
  `check_release_bundle OK: channel=${expectedChannel}, dir=${distDirRel}, dist=${distBytes} bytes (${(distBytes / 1024).toFixed(2)} KiB <= 840 KiB [860160 B]), distFiles=${distFiles.length}, docsChecked=${fusionDocs.length}, scanned=${codeFiles.length} files, report=${path.relative(root, reportPath).replace(/\\/g, '/')}`,
);

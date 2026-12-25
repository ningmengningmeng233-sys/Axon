import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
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

function dirSize(dir) {
  let total = 0;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    total += ent.isDirectory() ? dirSize(p) : fs.statSync(p).size;
  }
  return total;
}

const distBytes = dirSize(path.join(root, 'dist'));
assert.ok(distBytes <= 860160, `frontend dist/ must be <= 840 KiB (got ${distBytes} bytes)`);

// Check zero TODO/FIXME/unimplemented! in src/ and src-tauri/src/
function scanFiles(dir, exts) {
  const out = [];
  if (!fs.existsSync(dir)) return out;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    if (ent.name === 'node_modules' || ent.name === 'dist' || ent.name === 'target') continue;
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) out.push(...scanFiles(p, exts));
    else if (exts.some((ext) => ent.name.endsWith(ext))) out.push(p);
  }
  return out;
}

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
  const builtPath = path.join(root, 'dist', distRel);
  assert.ok(fs.existsSync(builtPath), `integrity.rs requires missing dist asset: dist/${distRel}`);
  const builtTxt = fs.readFileSync(builtPath, 'utf8');
  assert.ok(builtTxt.includes(anchor), `integrity.rs anchor "${anchor}" missing in dist/${distRel}`);
}

assert.ok(
  !fs.existsSync(path.join(root, 'tools', 'wm-verify')),
  'removed tools/wm-verify directory must not exist',
);

const forbiddenTerm = '\u6c34\u5370';
const forbiddenMarkers = [forbiddenTerm, 'wm-verify', 'lh-surface-grain', 'lingohub.wm.d'];
const distFiles = scanFiles(path.join(root, 'dist'), ['.html', '.js', '.css']);
assert.ok(distFiles.length > 0, 'dist/ must contain built frontend assets');
for (const file of distFiles) {
  const rel = path.relative(path.join(root, 'dist'), file).replace(/\\/g, '/');
  assert.doesNotMatch(
    rel,
    /(?:^|\/)(?:vendor\/webquota|runtime\/python|experiments\/fusion)(?:$|\/)/i,
    `forbidden fusion boundary asset leaked into dist/: ${rel}`,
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
}

const winPkgScript = fs.readFileSync(path.join(root, 'scripts/package_release.mjs'), 'utf8');
const macPkgScript = fs.readFileSync(path.join(root, 'scripts/package_release_mac.sh'), 'utf8');
for (const token of ['vendor/webquota', 'runtime/python', 'experiments/fusion', 'cage_trust']) {
  const tokenRe = new RegExp(token.replace('/', '\\\\?/'));
  assert.match(winPkgScript, tokenRe, `package_release.mjs must forbid ${token} in lite bundle`);
  assert.match(macPkgScript, tokenRe, `package_release_mac.sh must forbid ${token} in lite bundle`);
}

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

const codeFiles = [
  ...scanFiles(path.join(root, 'src'), ['.ts', '.css']),
  ...scanFiles(path.join(root, 'src-tauri/src'), ['.rs']),
  ...scanFiles(path.join(root, 'src-tauri/crates'), ['.rs']),
];
for (const file of codeFiles) {
  const txt = fs.readFileSync(file, 'utf8');
  assert.doesNotMatch(txt, /\/\/\s*(TODO|FIXME)\b|unimplemented!\(\)/, `placeholder found in ${file}`);
}

console.log(
  `check_release_bundle OK: dist=${distBytes} bytes (${(distBytes / 1024).toFixed(2)} KiB <= 840 KiB [860160 B]), distFiles=${distFiles.length}, scanned=${codeFiles.length} files`,
);

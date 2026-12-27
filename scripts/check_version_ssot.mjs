import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const HARDCODED_PANEL_VER_RE = /['"`][^'"`\r\n]*\bv\d+\.\d+\.\d+\b[^'"`\r\n]*['"`]/;

const WORKSPACE_MEMBERS = [
  'src-tauri/crates/axon-core/Cargo.toml',
  'src-tauri/crates/axon-fingerprint/Cargo.toml',
  'src-tauri/crates/axon-media-scrub/Cargo.toml',
];

const EXTENSION_MANIFESTS = [
  'gemini-extension/manifest.chromium.json',
  'gemini-extension/manifest.firefox.json',
];

function parseTomlSections(content) {
  const sections = new Map();
  let current = '';
  sections.set(current, []);
  for (const rawLine of content.split(/\r?\n/)) {
    const line = rawLine.replace(/#.*$/, '').trim();
    if (!line) continue;
    const hdr = line.match(/^\[(.+)\]$/);
    if (hdr) {
      current = hdr[1].trim();
      if (!sections.has(current)) sections.set(current, []);
      continue;
    }
    sections.get(current).push(line);
  }
  return sections;
}

function getSectionLines(sections, name) {
  return sections.get(name) || [];
}

function findStringField(lines, key) {
  const re = new RegExp(`^${key}\\s*=\\s*"([^"]+)"$`);
  for (const line of lines) {
    const m = line.match(re);
    if (m) return m[1];
  }
  return null;
}

function hasWorkspaceVersion(lines) {
  return lines.some((line) => /^version\.workspace\s*=\s*true$/.test(line) || /^version\s*=\s*\{\s*workspace\s*=\s*true\s*\}$/.test(line));
}

export function verifyVersionSsot(rootDir, opts = {}) {
  const { checkPanelMain = true } = opts;
  const errors = [];

  const pkgPath = path.join(rootDir, 'package.json');
  let pkgVersion = '';
  if (!fs.existsSync(pkgPath)) {
    errors.push('missing package.json');
  } else {
    try {
      const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
      if (pkg.name !== 'axon') {
        errors.push(`package.json name must be "axon" (got ${JSON.stringify(pkg.name)})`);
      }
      pkgVersion = String(pkg.version || '').trim();
      if (!SEMVER_RE.test(pkgVersion)) {
        errors.push(`package.json version is not valid semver: "${pkgVersion}"`);
      }
    } catch (err) {
      errors.push(`failed to parse package.json: ${err.message}`);
    }
  }

  const rootCargoPath = path.join(rootDir, 'src-tauri/Cargo.toml');
  if (!fs.existsSync(rootCargoPath)) {
    errors.push('missing src-tauri/Cargo.toml');
  } else {
    const sections = parseTomlSections(fs.readFileSync(rootCargoPath, 'utf8'));
    const wsPkgLines = getSectionLines(sections, 'workspace.package');
    const wsVersion = findStringField(wsPkgLines, 'version');
    if (!wsVersion) {
      errors.push('src-tauri/Cargo.toml missing [workspace.package] version');
    } else if (pkgVersion && wsVersion !== pkgVersion) {
      errors.push(`src-tauri/Cargo.toml [workspace.package] version (${wsVersion}) != package.json (${pkgVersion})`);
    }

    const rootPkgLines = getSectionLines(sections, 'package');
    if (!hasWorkspaceVersion(rootPkgLines)) {
      errors.push('src-tauri/Cargo.toml [package] must use version.workspace = true');
    }
    const hardcodedRootVer = findStringField(rootPkgLines, 'version');
    if (hardcodedRootVer) {
      errors.push(`src-tauri/Cargo.toml [package] must not hardcode version = "${hardcodedRootVer}"`);
    }

    const macDeps = getSectionLines(sections, `target.'cfg(target_os = "macos")'.dependencies`);
    if (macDeps.some((line) => /^reqwest\s*=/.test(line))) {
      errors.push('src-tauri/Cargo.toml has duplicate reqwest under macOS target dependencies');
    }
  }

  for (const rel of WORKSPACE_MEMBERS) {
    const memberPath = path.join(rootDir, rel);
    if (!fs.existsSync(memberPath)) {
      errors.push(`missing workspace member manifest: ${rel}`);
      continue;
    }
    const sections = parseTomlSections(fs.readFileSync(memberPath, 'utf8'));
    const pkgLines = getSectionLines(sections, 'package');
    if (!hasWorkspaceVersion(pkgLines)) {
      errors.push(`${rel} [package] must use version.workspace = true`);
    }
    const hardcodedVer = findStringField(pkgLines, 'version');
    if (hardcodedVer) {
      errors.push(`${rel} [package] must not hardcode version = "${hardcodedVer}"`);
    }
  }

  const tauriConfPath = path.join(rootDir, 'src-tauri/tauri.conf.json');
  if (!fs.existsSync(tauriConfPath)) {
    errors.push('missing src-tauri/tauri.conf.json');
  } else {
    try {
      const conf = JSON.parse(fs.readFileSync(tauriConfPath, 'utf8'));
      if (conf.productName !== 'Axon') {
        errors.push(`src-tauri/tauri.conf.json productName must be "Axon" (got ${JSON.stringify(conf.productName)})`);
      }
      if (conf.version !== '../package.json') {
        errors.push(`src-tauri/tauri.conf.json version must be "../package.json" (got ${JSON.stringify(conf.version)})`);
      }
    } catch (err) {
      errors.push(`failed to parse src-tauri/tauri.conf.json: ${err.message}`);
    }
  }

  const publicConfPath = path.join(rootDir, 'src-tauri/tauri.public.conf.json');
  if (!fs.existsSync(publicConfPath)) {
    errors.push('missing src-tauri/tauri.public.conf.json');
  } else {
    try {
      const pubConf = JSON.parse(fs.readFileSync(publicConfPath, 'utf8'));
      if (pubConf?.build?.frontendDist !== '../dist-public') {
        errors.push(`src-tauri/tauri.public.conf.json build.frontendDist must be "../dist-public"`);
      }
    } catch (err) {
      errors.push(`failed to parse src-tauri/tauri.public.conf.json: ${err.message}`);
    }
  }

  for (const rel of EXTENSION_MANIFESTS) {
    const manifestPath = path.join(rootDir, rel);
    if (!fs.existsSync(manifestPath)) {
      errors.push(`missing extension manifest: ${rel}`);
      continue;
    }
    try {
      const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
      const manifestVer = String(manifest.version || '').trim();
      if (!SEMVER_RE.test(manifestVer)) {
        errors.push(`${rel} version is not valid semver: "${manifestVer}"`);
      } else if (pkgVersion && manifestVer !== pkgVersion) {
        errors.push(`${rel} version (${manifestVer}) != package.json (${pkgVersion})`);
      }
    } catch (err) {
      errors.push(`failed to parse ${rel}: ${err.message}`);
    }
  }

  if (checkPanelMain) {
    const panelMainPath = path.join(rootDir, 'src/panel/main.ts');
    if (!fs.existsSync(panelMainPath)) {
      errors.push('missing src/panel/main.ts');
    } else {
      const mainTs = fs.readFileSync(panelMainPath, 'utf8');
      const hit = mainTs.match(HARDCODED_PANEL_VER_RE);
      if (hit) {
        errors.push(`src/panel/main.ts contains hardcoded version literal: ${hit[0]}`);
      }
    }
  }

  return { ok: errors.length === 0, version: pkgVersion, errors };
}

function writeFixture(baseDir, overrides = {}) {
  const files = {
    'package.json': JSON.stringify({ name: 'axon', version: '2.3.0' }, null, 2),
    'src-tauri/Cargo.toml': [
      '[workspace]',
      'members = [".", "crates/axon-core", "crates/axon-fingerprint", "crates/axon-media-scrub"]',
      '[workspace.package]',
      'version = "2.3.0"',
      'edition = "2021"',
      '[package]',
      'name = "axon-desktop"',
      'version.workspace = true',
      'edition.workspace = true',
      '[target.\'cfg(target_os = "macos")\'.dependencies]',
      'tempfile = "3"',
    ].join('\n'),
    'src-tauri/crates/axon-core/Cargo.toml': '[package]\nname = "axon-core"\nversion.workspace = true\nedition.workspace = true\n',
    'src-tauri/crates/axon-fingerprint/Cargo.toml': '[package]\nname = "axon-fingerprint"\nversion.workspace = true\nedition.workspace = true\n',
    'src-tauri/crates/axon-media-scrub/Cargo.toml': '[package]\nname = "axon-media-scrub"\nversion.workspace = true\nedition.workspace = true\n',
    'src-tauri/tauri.conf.json': JSON.stringify({ productName: 'Axon', version: '../package.json' }, null, 2),
    'src-tauri/tauri.public.conf.json': JSON.stringify({ build: { frontendDist: '../dist-public' } }, null, 2),
    'gemini-extension/manifest.chromium.json': JSON.stringify({ manifest_version: 3, version: '2.3.0' }, null, 2),
    'gemini-extension/manifest.firefox.json': JSON.stringify({ manifest_version: 3, version: '2.3.0' }, null, 2),
    'src/panel/main.ts': 'const verText = `智枢 v${__APP_VERSION__}`;\n',
    ...overrides,
  };
  for (const [rel, content] of Object.entries(files)) {
    const full = path.join(baseDir, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, content, 'utf8');
  }
}

function runSelfTest() {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'axon-ssot-test-'));
  try {
    const cases = [
      {
        name: 'valid_ssot_passes',
        overrides: {},
        expectOk: true,
      },
      {
        name: 'rejects_workspace_version_mismatch',
        overrides: {
          'src-tauri/Cargo.toml': [
            '[workspace.package]',
            'version = "2.2.0"',
            '[package]',
            'name = "axon-desktop"',
            'version.workspace = true',
          ].join('\n'),
        },
        expectOk: false,
        expectErrRe: /workspace\.package.*2\.2\.0.*2\.3\.0/,
      },
      {
        name: 'rejects_root_hardcoded_version',
        overrides: {
          'src-tauri/Cargo.toml': [
            '[workspace.package]',
            'version = "2.3.0"',
            '[package]',
            'name = "axon-desktop"',
            'version = "2.3.0"',
          ].join('\n'),
        },
        expectOk: false,
        expectErrRe: /version\.workspace = true/,
      },
      {
        name: 'rejects_member_hardcoded_version',
        overrides: {
          'src-tauri/crates/axon-core/Cargo.toml': '[package]\nname = "axon-core"\nversion = "2.2.0"\n',
        },
        expectOk: false,
        expectErrRe: /axon-core\/Cargo\.toml/,
      },
      {
        name: 'rejects_tauri_conf_hardcoded_version',
        overrides: {
          'src-tauri/tauri.conf.json': JSON.stringify({ productName: 'Axon', version: '2.2.0' }),
        },
        expectOk: false,
        expectErrRe: /tauri\.conf\.json version must be/,
      },
      {
        name: 'rejects_panel_main_hardcoded_version',
        overrides: {
          'src/panel/main.ts': "const verText = '智枢 v2.2.0';\n",
        },
        expectOk: false,
        expectErrRe: /src\/panel\/main\.ts contains hardcoded version literal/,
      },
      {
        name: 'rejects_duplicate_macos_reqwest',
        overrides: {
          'src-tauri/Cargo.toml': [
            '[workspace.package]',
            'version = "2.3.0"',
            '[package]',
            'name = "axon-desktop"',
            'version.workspace = true',
            '[target.\'cfg(target_os = "macos")\'.dependencies]',
            'reqwest = { version = "0.12" }',
          ].join('\n'),
        },
        expectOk: false,
        expectErrRe: /duplicate reqwest/,
      },
      {
        name: 'rejects_wrong_package_and_product_name',
        overrides: {
          'package.json': JSON.stringify({ name: 'lingohub', version: '2.3.0' }),
          'src-tauri/tauri.conf.json': JSON.stringify({ productName: 'LingoHub', version: '../package.json' }),
        },
        expectOk: false,
        expectErrRe: /productName must be "Axon"/,
      },
      {
        name: 'rejects_chromium_manifest_version_mismatch',
        overrides: {
          'gemini-extension/manifest.chromium.json': JSON.stringify({ manifest_version: 3, version: '2.2.0' }),
        },
        expectOk: false,
        expectErrRe: /manifest\.chromium\.json version \(2\.2\.0\) != package\.json \(2\.3\.0\)/,
      },
      {
        name: 'rejects_firefox_manifest_version_mismatch',
        overrides: {
          'gemini-extension/manifest.firefox.json': JSON.stringify({ manifest_version: 3, version: '2.2.0' }),
        },
        expectOk: false,
        expectErrRe: /manifest\.firefox\.json version \(2\.2\.0\) != package\.json \(2\.3\.0\)/,
      },
    ];

    for (const tc of cases) {
      const caseDir = path.join(tmpRoot, tc.name);
      writeFixture(caseDir, tc.overrides);
      const res = verifyVersionSsot(caseDir);
      assert.equal(res.ok, tc.expectOk, `case ${tc.name}: expected ok=${tc.expectOk}, got errors=${JSON.stringify(res.errors)}`);
      if (!tc.expectOk && tc.expectErrRe) {
        assert.ok(
          res.errors.some((e) => tc.expectErrRe.test(e)),
          `case ${tc.name}: expected error matching ${tc.expectErrRe}, got ${JSON.stringify(res.errors)}`,
        );
      }
    }

    console.log(`check_version_ssot --self-test OK (${cases.length}/${cases.length} cases passed)`);
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  if (process.argv.includes('--self-test')) {
    runSelfTest();
    process.exit(0);
  }
  const skipPanel = process.argv.includes('--skip-panel-main');
  const res = verifyVersionSsot(process.cwd(), { checkPanelMain: !skipPanel });
  if (!res.ok) {
    for (const err of res.errors) {
      console.error(`VERSION_SSOT_FAIL: ${err}`);
    }
    process.exit(1);
  }
  console.log(`check_version_ssot OK: version=${res.version}`);
}

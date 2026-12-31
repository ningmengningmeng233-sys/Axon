import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { deepBinaryPrivacyScan } from './scan_binary_privacy.mjs';

const EDITION_PROFILES = Object.freeze({
  full: Object.freeze({
    featRules: true,
    featMulti: true,
    buildEdition: 'full',
    cargoFeatures: 'custom-protocol,fusion-b04,fusion-p1,private-ext,agent-rules,multi-instance',
  }),
  rules_only: Object.freeze({
    featRules: true,
    featMulti: false,
    buildEdition: 'lite',
    cargoFeatures: 'custom-protocol,fusion-b04,fusion-p1,private-ext,agent-rules',
  }),
  multi_only: Object.freeze({
    featRules: false,
    featMulti: true,
    buildEdition: 'lite',
    cargoFeatures: 'custom-protocol,fusion-b04,fusion-p1,private-ext,multi-instance',
  }),
  lite_base: Object.freeze({
    featRules: false,
    featMulti: false,
    buildEdition: 'lite',
    cargoFeatures: 'custom-protocol,fusion-b04,fusion-p1,private-ext',
  }),
});

const root = process.cwd();
const isWin = process.platform === 'win32';
const npmCmd = isWin ? 'npm.cmd' : 'npm';

function getCliArgValue(flag) {
  const idx = process.argv.indexOf(flag);
  if (idx >= 0 && idx + 1 < process.argv.length) {
    return process.argv[idx + 1];
  }
  const prefix = `${flag}=`;
  const eqArg = process.argv.find((a) => a.startsWith(prefix));
  return eqArg ? eqArg.slice(prefix.length) : null;
}

const dryRun = process.argv.includes('--dry-run');
const frontendOnly = process.argv.includes('--frontend-only');
const skipPackage = process.argv.includes('--skip-package');
const useTauriCli = process.argv.includes('--tauri-cli');

const editionKey = (getCliArgValue('--edition') || 'full').trim();
const editionProfile = EDITION_PROFILES[editionKey];
assert.ok(
  editionProfile,
  `Invalid --edition "${editionKey}" (expected one of: ${Object.keys(EDITION_PROFILES).join(', ')})`,
);

const prebuiltExeArg = getCliArgValue('--exe');
const liteExeArg = getCliArgValue('--lite-exe');
const fullExeArg = getCliArgValue('--full-exe');
const isSplitExePackaging = Boolean(liteExeArg || fullExeArg);
if (isSplitExePackaging) {
  assert.ok(
    liteExeArg && fullExeArg,
    'Split-edition packaging requires BOTH --lite-exe <path> and --full-exe <path>',
  );
}
const prebuiltExePath = prebuiltExeArg ? path.resolve(root, prebuiltExeArg) : null;
const liteExePath = liteExeArg ? path.resolve(root, liteExeArg) : null;
const fullExePath = fullExeArg ? path.resolve(root, fullExeArg) : null;

const outDir = path.resolve(root, getCliArgValue('--out-dir') || 'release-dist');
const distPublicDir = path.join(root, 'dist-public');
const tauriDir = path.join(root, 'src-tauri');
const publicConfPath = path.join(tauriDir, 'tauri.public.conf.json');
const pkgPath = path.join(root, 'package.json');

assert.ok(fs.existsSync(pkgPath), `Missing ${pkgPath}`);
assert.ok(fs.existsSync(publicConfPath), `Missing ${publicConfPath}`);

const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
const publicConfRaw = fs.readFileSync(publicConfPath, 'utf8').trim();
const publicConf = JSON.parse(publicConfRaw);
assert.equal(
  publicConf?.build?.frontendDist,
  '../dist-public',
  'src-tauri/tauri.public.conf.json must set build.frontendDist = "../dist-public"',
);
assert.equal(
  publicConf?.build?.beforeBuildCommand,
  '',
  'src-tauri/tauri.public.conf.json must set build.beforeBuildCommand = ""',
);

const targetDir = path.resolve(
  root,
  getCliArgValue('--target-dir')
    || process.env.CARGO_TARGET_DIR
    || path.join(tauriDir, 'target-public'),
);

function runStep(cmd, args, opts = {}) {
  const display = `${cmd} ${args.join(' ')}`;
  console.log(`[release_public] > ${display}`);
  if (dryRun) return '';
  return execFileSync(cmd, args, {
    cwd: opts.cwd || root,
    env: opts.env || process.env,
    stdio: opts.capture ? ['ignore', 'pipe', 'inherit'] : 'inherit',
    shell: isWin && cmd.endsWith('.cmd'),
  });
}

function buildSanitizedRustflags(env) {
  const baseFlags = execFileSync(process.execPath, [path.join(root, 'scripts/package_release.mjs'), '--print-rustflags'], {
    cwd: root,
    env,
    encoding: 'utf8',
  }).trim();

  const extras = [];
  const seen = new Set(baseFlags.split(/\s+/));
  const addRemap = (src, dst) => {
    if (!src) return;
    const norm = src.trim();
    if (!norm) return;
    for (const variant of [norm, norm.replace(/\\/g, '/')]) {
      const flag = `--remap-path-prefix=${variant}=${dst}`;
      if (!seen.has(flag)) {
        seen.add(flag);
        extras.push(flag);
      }
    }
  };

  addRemap(targetDir, '/tgt');
  const targetParent = path.dirname(targetDir);
  if (targetParent && targetParent !== path.parse(targetParent).root) {
    addRemap(targetParent, '/rt');
  }
  const cargoHome = env.CARGO_HOME;
  if (cargoHome) {
    addRemap(cargoHome, '/c');
  }
  return [baseFlags, ...extras].filter(Boolean).join(' ');
}

function sha256File(filePath) {
  const hash = crypto.createHash('sha256');
  hash.update(fs.readFileSync(filePath));
  return hash.digest('hex').toUpperCase();
}

function writeSha256Manifest(dir, extraFiles = []) {
  const entries = [];
  if (fs.existsSync(dir)) {
    for (const name of fs.readdirSync(dir).sort()) {
      if (/\.(zip|exe|dmg|AppImage|deb)$/i.test(name)) {
        const full = path.join(dir, name);
        if (fs.statSync(full).isFile()) {
          entries.push({ name, hash: sha256File(full) });
        }
      }
    }
  }
  for (const full of extraFiles) {
    if (full && fs.existsSync(full) && fs.statSync(full).isFile()) {
      const name = path.basename(full);
      if (!entries.some((e) => e.name === name)) {
        entries.push({ name, hash: sha256File(full) });
      }
    }
  }
  if (entries.length === 0) return;
  fs.mkdirSync(dir, { recursive: true });
  const lines = entries.map((e) => `${e.hash}  ${e.name}`).join('\n') + '\n';
  fs.writeFileSync(path.join(dir, 'SHA256SUMS.txt'), lines, 'utf8');
  console.log(`[release_public] wrote SHA256SUMS.txt (${entries.length} artifacts)`);
}

console.log(
  `[release_public] version=${pkg.version} edition=${editionKey} buildEdition=${editionProfile.buildEdition} featRules=${editionProfile.featRules} featMulti=${editionProfile.featMulti} mode=${dryRun ? 'dry-run' : frontendOnly ? 'frontend-only' : isSplitExePackaging ? 'split-package' : 'full'} outDir=${outDir} targetDir=${targetDir}`,
);

// Step 1: Clean dist-public
if (dryRun) {
  console.log(`[release_public] (dry-run) clean ${distPublicDir}`);
} else {
  fs.rmSync(distPublicDir, { recursive: true, force: true });
}

// Step 2: Build sanitized public frontend into dist-public/
const frontendEnv = {
  ...process.env,
  VITE_PUBLIC_DIST: '1',
  VITE_FUSION_TIER: 'L3',
  VITE_ENABLE_B04: '1',
  VITE_ENABLE_P1: '1',
  VITE_FEAT_RULES: editionProfile.featRules ? '1' : '0',
  VITE_FEAT_MULTI_INSTANCE: editionProfile.featMulti ? '1' : '0',
  VITE_AXON_EDITION: editionProfile.buildEdition,
};
runStep(npmCmd, ['run', 'build'], { env: frontendEnv });

// Step 3: Run release bundle gate on dist-public/ (strict 1,228,800 B core / 184,320 B i18n-en)
runStep(
  process.execPath,
  [
    path.join(root, 'scripts/check_release_bundle.mjs'),
    '--dir=dist-public',
    '--channel=public',
    `--report=${path.join(outDir, 'ASSET_REPORT.public.json')}`,
  ],
  { env: frontendEnv },
);

if (frontendOnly) {
  console.log('[release_public] frontend-only pipeline complete.');
  process.exit(0);
}

// Step 4: Compile sanitized public Rust binary (or validate supplied split-edition prebuilt EXEs)
const rustEnv = {
  ...process.env,
  CARGO_TARGET_DIR: targetDir,
  TAURI_CONFIG: publicConfRaw,
  VITE_PUBLIC_DIST: '1',
  VITE_FEAT_RULES: frontendEnv.VITE_FEAT_RULES,
  VITE_FEAT_MULTI_INSTANCE: frontendEnv.VITE_FEAT_MULTI_INSTANCE,
  VITE_AXON_EDITION: editionProfile.buildEdition,
  AXON_BUILD_EDITION: editionProfile.buildEdition,
};
rustEnv.RUSTFLAGS = buildSanitizedRustflags(rustEnv);

const exeCandidates = isWin
  ? [path.join(targetDir, 'release', 'Axon.exe'), path.join(targetDir, 'release', 'axon.exe')]
  : [path.join(targetDir, 'release', 'Axon'), path.join(targetDir, 'release', 'axon')];

if (isSplitExePackaging) {
  if (dryRun) {
    console.log(`[release_public] (dry-run) skip cargo build (prebuilt --lite-exe=${liteExePath} --full-exe=${fullExePath})`);
    console.log(`[release_public] (dry-run) deep privacy scan -> ${liteExePath} & ${fullExePath}`);
    if (!skipPackage) {
      console.log(
        `[release_public] (dry-run) package_release.mjs --require-remap --public-dist --lite-exe ${liteExePath} --full-exe ${fullExePath} --out-dir ${outDir}`,
      );
    }
    console.log('[release_public] dry-run OK.');
    process.exit(0);
  }
  assert.ok(fs.existsSync(liteExePath), `Missing --lite-exe binary: ${liteExePath}`);
  assert.ok(fs.existsSync(fullExePath), `Missing --full-exe binary: ${fullExePath}`);
  deepBinaryPrivacyScan(liteExePath);
  deepBinaryPrivacyScan(fullExePath);
} else if (prebuiltExePath) {
  if (dryRun) {
    console.log(`[release_public] (dry-run) skip cargo build (prebuilt --exe=${prebuiltExePath})`);
    console.log(`[release_public] (dry-run) deep privacy scan -> ${prebuiltExePath}`);
    console.log('[release_public] dry-run OK.');
    process.exit(0);
  }
  assert.ok(fs.existsSync(prebuiltExePath), `Missing --exe binary: ${prebuiltExePath}`);
  deepBinaryPrivacyScan(prebuiltExePath);
} else {
  if (dryRun) {
    console.log(`[release_public] (dry-run) AXON_BUILD_EDITION=${rustEnv.AXON_BUILD_EDITION}`);
    console.log(`[release_public] (dry-run) CARGO_FEATURES=${editionProfile.cargoFeatures}`);
    console.log(`[release_public] (dry-run) TAURI_CONFIG=${publicConfRaw}`);
    console.log(`[release_public] (dry-run) RUSTFLAGS=${rustEnv.RUSTFLAGS}`);
  } else {
    const buildRs = path.join(tauriDir, 'build.rs');
    const now = new Date();
    fs.utimesSync(buildRs, now, now);
  }

  if (useTauriCli) {
    runStep(
      npmCmd,
      [
        'exec',
        '--',
        'tauri',
        'build',
        '--config',
        'src-tauri/tauri.public.conf.json',
        '--',
        '--locked',
        '--no-default-features',
        '--features',
        editionProfile.cargoFeatures,
        '-j',
        '2',
      ],
      { env: rustEnv },
    );
  } else {
    runStep(
      'cargo',
      [
        'build',
        '--release',
        '--locked',
        '--no-default-features',
        '--features',
        editionProfile.cargoFeatures,
        '-j',
        '2',
      ],
      { cwd: tauriDir, env: rustEnv },
    );
  }

  if (dryRun) {
    console.log(`[release_public] (dry-run) deep privacy scan -> ${exeCandidates[0]}`);
    if (!skipPackage) {
      console.log(
        `[release_public] (dry-run) package_release.mjs --require-remap --public-dist --expected-edition ${editionProfile.buildEdition} --exe ${exeCandidates[0]} --out-dir ${outDir}`,
      );
    }
    console.log('[release_public] dry-run OK.');
    process.exit(0);
  }
}

const builtExe = isSplitExePackaging
  ? null
  : prebuiltExePath || exeCandidates.find((p) => fs.existsSync(p));
if (!isSplitExePackaging && !prebuiltExePath) {
  assert.ok(builtExe, `Built public binary not found in ${path.join(targetDir, 'release')}`);
  console.log(`[release_public] built public binary: ${builtExe} (${fs.statSync(builtExe).size} bytes, sha256=${sha256File(builtExe)})`);
  // Step 5: Deep binary ASCII + UTF-16LE privacy audit (23 baseline rules)
  deepBinaryPrivacyScan(builtExe);
}

// Step 6: Package unified all-in-one release ZIP & SHA-256 manifest
if (!skipPackage && isWin) {
  const pkgEnv = {
    ...rustEnv,
    RELEASE_VERSION: pkg.version,
  };
  const pkgArgs = [
    path.join(root, 'scripts/package_release.mjs'),
    '--require-remap',
    '--public-dist',
    ...(isSplitExePackaging
      ? ['--lite-exe', liteExePath, '--full-exe', fullExePath]
      : editionProfile.buildEdition === 'full'
        ? ['--full-only', '--expected-edition', 'full', '--exe', builtExe]
        : ['--with-lite', '--expected-edition', editionProfile.buildEdition, '--exe', builtExe]),
    '--out-dir',
    outDir,
  ];
  runStep(process.execPath, pkgArgs, { env: pkgEnv });
} else {
  writeSha256Manifest(outDir, isSplitExePackaging ? [liteExePath, fullExePath] : [builtExe]);
}

console.log('[release_public] PUBLIC_RELEASE_ALL_OK');

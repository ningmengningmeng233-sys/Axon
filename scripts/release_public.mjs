import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';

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

function deepBinaryPrivacyScan(binPath) {
  const buf = fs.readFileSync(binPath);
  const ascii = buf.toString('latin1').toLowerCase();
  const utf16 = buf.toString('utf16le').toLowerCase();

  let username = '';
  try {
    username = (os.userInfo().username || '').toLowerCase();
  } catch {
    username = '';
  }

  const needles = [
    username && username.length >= 4 && !/^(root|user|admin|runner)$/i.test(username) ? username : '',
    `c:${'\\'}users${'\\'}`,
    'c:/users/',
    `f:${'\\'}ai`,
    'f:/ai',
    'target-lingoball',
    'startokenc1connect',
    'startoken',
    'hark-gateway',
    'cmdc-pak',
    'cmdc-pool',
    'magpie-codex',
    'magpie-windows-amd64',
    'haoran168',
    'dafeiyu',
    'ningmeng',
    'e2e-test-hooks',
  ].filter(Boolean);

  const leaks = [];
  for (const needle of needles) {
    const ia = ascii.indexOf(needle);
    const iu = utf16.indexOf(needle);
    if (ia >= 0 || iu >= 0) {
      leaks.push({ needle, asciiOffset: ia, utf16Offset: iu });
    }
  }
  assert.equal(
    leaks.length,
    0,
    `DEEP BINARY PRIVACY LEAK in ${binPath}: ${JSON.stringify(leaks)}`,
  );
  console.log(`[release_public] deep binary privacy scan PASS (0 leaks across ${needles.length} needles)`);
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
  `[release_public] version=${pkg.version} mode=${dryRun ? 'dry-run' : frontendOnly ? 'frontend-only' : 'full'} outDir=${outDir} targetDir=${targetDir}`,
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
};
runStep(npmCmd, ['run', 'build'], { env: frontendEnv });

// Step 3: Run release bundle gate on dist-public/
runStep(
  process.execPath,
  [
    path.join(root, 'scripts/check_release_bundle.mjs'),
    '--dir=dist-public',
    '--channel=public',
    `--report=${path.join(outDir, 'ASSET_REPORT.json')}`,
  ],
  { env: frontendEnv },
);

if (frontendOnly) {
  console.log('[release_public] frontend-only pipeline complete.');
  process.exit(0);
}

// Step 4: Compile full-capability sanitized public Rust binary (private-ext enabled, personal-gateways disabled + tauri.public.conf.json + remap-path-prefix)
const rustEnv = {
  ...process.env,
  CARGO_TARGET_DIR: targetDir,
  TAURI_CONFIG: publicConfRaw,
  VITE_PUBLIC_DIST: '1',
};
rustEnv.RUSTFLAGS = buildSanitizedRustflags(rustEnv);

if (dryRun) {
  console.log(`[release_public] (dry-run) TAURI_CONFIG=${publicConfRaw}`);
  console.log(`[release_public] (dry-run) RUSTFLAGS=${rustEnv.RUSTFLAGS}`);
} else {
  // Touch build.rs so tauri-build re-evaluates TAURI_CONFIG & embeds ../dist-public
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
      'custom-protocol,fusion-b04,fusion-p1,private-ext',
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
      'custom-protocol,fusion-b04,fusion-p1,private-ext',
      '-j',
      '2',
    ],
    { cwd: tauriDir, env: rustEnv },
  );
}

const exeCandidates = isWin
  ? [path.join(targetDir, 'release', 'LingoHub.exe'), path.join(targetDir, 'release', 'lingohub.exe')]
  : [path.join(targetDir, 'release', 'LingoHub'), path.join(targetDir, 'release', 'lingohub')];

if (dryRun) {
  console.log(`[release_public] (dry-run) deep privacy scan -> ${exeCandidates[0]}`);
  if (!skipPackage) {
    console.log(
      `[release_public] (dry-run) package_release.mjs --require-remap --public-dist --allow-l3-size --exe ${exeCandidates[0]} --out-dir ${outDir}`,
    );
  }
  console.log('[release_public] dry-run OK.');
  process.exit(0);
}

const builtExe = exeCandidates.find((p) => fs.existsSync(p));
assert.ok(builtExe, `Built public binary not found in ${path.join(targetDir, 'release')}`);
console.log(`[release_public] built public binary: ${builtExe} (${fs.statSync(builtExe).size} bytes, sha256=${sha256File(builtExe)})`);

// Step 5: Deep binary ASCII + UTF-16LE privacy audit
deepBinaryPrivacyScan(builtExe);

// Step 6: Package release ZIPs & SHA-256 manifest
if (!skipPackage && isWin) {
  const pkgEnv = {
    ...rustEnv,
    RELEASE_VERSION: pkg.version,
    ALLOW_L3_SIZE: '1',
  };
  runStep(
    process.execPath,
    [
      path.join(root, 'scripts/package_release.mjs'),
      '--require-remap',
      '--public-dist',
      '--allow-l3-size',
      '--exe',
      builtExe,
      '--out-dir',
      outDir,
    ],
    { env: pkgEnv },
  );
}
writeSha256Manifest(outDir, [builtExe]);
console.log('[release_public] PUBLIC_RELEASE_ALL_OK');

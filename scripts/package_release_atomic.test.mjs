import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { liteSizePolicy } from './lite_size_policy.mjs';
import {
  MAX_LITE_ZIP_BYTES,
  assertEntriesClean,
  detectBinaryEdition,
  packageStagedBatch,
  sha256File,
} from './package_release.mjs';
import { verifyWorkflowContracts } from './check_release_bundle.mjs';

const silentLogger = { log() {} };

function makeTempWorkspace(prefix = 'axon-wo01-') {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  const outDir = path.join(dir, 'release-dist');
  fs.mkdirSync(outDir, { recursive: true });
  const exePath = path.join(dir, 'Axon.exe');
  fs.writeFileSync(exePath, Buffer.from('MZ-dummy-axon-binary'));
  return { dir, outDir, exePath };
}

function seedExistingSuccessfulBatch(outDir, version = '2.3.0') {
  const oldLite = `智枢-v${version}-Windows轻量精简版.zip`;
  const oldLiteSha = `${oldLite}.sha256`;
  const oldExt = '智枢-网页桥扩展.zip';
  const oldExtSha = `${oldExt}.sha256`;
  const legacyOld = '智枢试验版-v2.2.0-Windows轻量精简版.zip';
  const legacyOldSha = `${legacyOld}.sha256`;
  const keepReport = 'ASSET_REPORT.public.json';

  fs.writeFileSync(path.join(outDir, oldLite), Buffer.from('OLD_LITE_GOOD_BATCH'));
  fs.writeFileSync(path.join(outDir, oldLiteSha), `OLD_LITE_HASH  ${oldLite}\r\n`, 'utf8');
  fs.writeFileSync(path.join(outDir, oldExt), Buffer.from('OLD_EXT_GOOD_BATCH'));
  fs.writeFileSync(path.join(outDir, oldExtSha), `OLD_EXT_HASH  ${oldExt}\r\n`, 'utf8');
  fs.writeFileSync(path.join(outDir, legacyOld), Buffer.from('LEGACY_220'));
  fs.writeFileSync(path.join(outDir, legacyOldSha), `LEGACY_HASH  ${legacyOld}\r\n`, 'utf8');
  fs.writeFileSync(path.join(outDir, keepReport), '{"channel":"public"}\n', 'utf8');
  fs.writeFileSync(path.join(outDir, 'SHA256SUMS.txt'), `OLD_MANIFEST_MARKER  ${oldLite}\r\n`, 'utf8');

  return { oldLite, oldLiteSha, oldExt, oldExtSha, legacyOld, legacyOldSha, keepReport };
}

function listDirFiles(dir) {
  return fs.readdirSync(dir).sort();
}

function hasStagingDir(dir) {
  return fs.readdirSync(dir).some((name) => name.startsWith('_staging-'));
}

test('WO-01B file-level boundary: 0 B lite ZIP is rejected and preserves prior successful batch', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('wo01b-zero-');
  try {
    const seeded = seedExistingSuccessfulBatch(outDir, '2.3.0');
    const beforeFiles = listDirFiles(outDir);
    const beforeSums = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');

    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          exePath,
          version: '2.3.1',
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.alloc(0));
            return { tutorialCount: 1 };
          },
          buildExtZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('EXT_NEW'));
          },
          assertCleanZipFn: () => ['智枢/Axon.exe'],
          verifyExtZipFn: () => ['智枢-网页桥扩展/chromium/manifest.json'],
          logger: silentLogger,
        }),
      /LITE ZIP SIZE VIOLATION.*0 bytes/,
    );

    assert.equal(hasStagingDir(outDir), false, 'staging dir must be cleaned on failure');
    assert.deepEqual(listDirFiles(outDir), beforeFiles, 'outDir files must remain untouched');
    assert.equal(fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8'), beforeSums);
    assert.equal(fs.readFileSync(path.join(outDir, seeded.oldLite), 'utf8'), 'OLD_LITE_GOOD_BATCH');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WO-01B file-level boundary: exact 6,291,456 B (6 MiB) lite ZIP succeeds, promotes atomically, and cleans superseded ZIPs', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('wo01b-exact-');
  try {
    const seeded = seedExistingSuccessfulBatch(outDir, '2.3.0');
    const exactBuf = Buffer.alloc(MAX_LITE_ZIP_BYTES, 0x41);
    const extBuf = Buffer.from('NEW_EXT_ZIP_BYTES');

    const result = packageStagedBatch({
      outDir,
      exePath,
      version: '2.3.1',
      litePolicy: liteSizePolicy(['--public-dist', '--allow-l3-size'], { ALLOW_L3_SIZE: '1' }, MAX_LITE_ZIP_BYTES),
      buildLiteZip: ({ zipPath }) => {
        fs.writeFileSync(zipPath, exactBuf);
        return { tutorialCount: 3 };
      },
      buildExtZip: ({ zipPath }) => {
        fs.writeFileSync(zipPath, extBuf);
      },
      assertCleanZipFn: () => ['智枢/Axon.exe'],
      verifyExtZipFn: () => ['智枢-网页桥扩展/chromium/manifest.json'],
      logger: silentLogger,
    });

    assert.equal(result.liteZipBytes, 6291456);
    assert.equal(hasStagingDir(outDir), false, 'staging dir must be removed after promotion');

    const newLitePath = path.join(outDir, result.liteZipName);
    const newLiteShaPath = `${newLitePath}.sha256`;
    assert.equal(fs.statSync(newLitePath).size, 6291456);

    const shaText = fs.readFileSync(newLiteShaPath, 'utf8').trim();
    assert.equal(shaText, `${sha256File(newLitePath)}  ${result.liteZipName}`);
    assert.doesNotMatch(shaText, /_staging-/, 'per-artifact sha256 must record final filename only');

    const sumsText = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');
    assert.match(sumsText, new RegExp(`${sha256File(newLitePath)}  ${result.liteZipName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`));
    assert.match(sumsText, /智枢-网页桥扩展\.zip/);

    // Superseded version zips cleaned; non-release files (ASSET_REPORT) preserved.
    assert.equal(fs.existsSync(path.join(outDir, seeded.oldLite)), false, 'superseded v2.3.0 lite zip should be cleaned');
    assert.equal(fs.existsSync(path.join(outDir, seeded.legacyOld)), false, 'legacy v2.2.0 lite zip should be cleaned');
    assert.equal(fs.existsSync(path.join(outDir, seeded.keepReport)), true, 'ASSET_REPORT.public.json must be preserved');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WO-01B file-level boundary: 6,291,457 B (6 MiB + 1 B) public lite ZIP is rejected even with legacy override flags', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('wo01b-over-');
  try {
    const seeded = seedExistingSuccessfulBatch(outDir, '2.3.0');
    const beforeFiles = listDirFiles(outDir);
    const beforeSums = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');

    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          exePath,
          version: '2.3.1',
          litePolicy: liteSizePolicy(['--public-dist', '--allow-l3-size'], { ALLOW_L3_SIZE: '1' }, MAX_LITE_ZIP_BYTES),
          buildLiteZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.alloc(MAX_LITE_ZIP_BYTES + 1, 0x42));
            return { tutorialCount: 1 };
          },
          buildExtZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('EXT_NEW'));
          },
          assertCleanZipFn: () => ['智枢/Axon.exe'],
          verifyExtZipFn: () => ['智枢-网页桥扩展/chromium/manifest.json'],
          logger: silentLogger,
        }),
      /LITE ZIP SIZE VIOLATION.*6291457 bytes/,
    );

    assert.equal(hasStagingDir(outDir), false);
    assert.deepEqual(listDirFiles(outDir), beforeFiles);
    assert.equal(fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8'), beforeSums);
    assert.equal(fs.readFileSync(path.join(outDir, seeded.oldLite), 'utf8'), 'OLD_LITE_GOOD_BATCH');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WO-01B fault injection: content/privacy check failure preserves prior batch with zero leftover staging files', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('wo01b-cleanfail-');
  try {
    seedExistingSuccessfulBatch(outDir, '2.3.0');
    const beforeFiles = listDirFiles(outDir);
    const beforeSums = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');

    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          exePath,
          version: '2.3.1',
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('LEAKED_ZIP'));
            return { tutorialCount: 1 };
          },
          buildExtZip: () => {
            throw new Error('should not build ext after lite content check fails');
          },
          assertCleanZipFn: () => {
            throw new Error('PRIVACY VIOLATION (secrets.enc): injected failure');
          },
          verifyExtZipFn: () => [],
          logger: silentLogger,
        }),
      /PRIVACY VIOLATION \(secrets\.enc\)/,
    );

    assert.equal(hasStagingDir(outDir), false);
    assert.deepEqual(listDirFiles(outDir), beforeFiles);
    assert.equal(fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8'), beforeSums);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WO-01B fault injection: per-artifact SHA256 write failure preserves prior batch and leaves no promoted artifacts', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('wo01b-shafail-');
  try {
    seedExistingSuccessfulBatch(outDir, '2.3.0');
    const beforeFiles = listDirFiles(outDir);
    const beforeSums = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');

    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          exePath,
          version: '2.3.1',
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('VALID_LITE_ZIP'));
            return { tutorialCount: 1 };
          },
          buildExtZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('VALID_EXT_ZIP'));
          },
          assertCleanZipFn: () => ['智枢/Axon.exe'],
          verifyExtZipFn: () => ['智枢-网页桥扩展/chromium/manifest.json'],
          writeShaFn: () => {
            throw new Error('ENOSPC: injected sha256 write failure');
          },
          logger: silentLogger,
        }),
      /injected sha256 write failure/,
    );

    assert.equal(hasStagingDir(outDir), false);
    assert.deepEqual(listDirFiles(outDir), beforeFiles);
    assert.equal(fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8'), beforeSums);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WO-01B fault injection: promotion rename failure with existing same-named files rolls back cleanly to prior batch', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('wo01b-promotefail-');
  try {
    const seeded = seedExistingSuccessfulBatch(outDir, '2.3.0');
    const beforeFiles = listDirFiles(outDir);
    const beforeLite = fs.readFileSync(path.join(outDir, seeded.oldLite), 'utf8');
    const beforeExt = fs.readFileSync(path.join(outDir, seeded.oldExt), 'utf8');
    const beforeSums = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');

    let promoteCalls = 0;
    const faultFs = {
      ...fs,
      renameSync(src, dest) {
        // Inject failure right after the first promoted artifact (on SHA256SUMS.txt or 3rd artifact promotion)
        const isBackupMove = dest.includes('_backup');
        const isRollbackMove = src.includes('_backup');
        if (!isBackupMove && !isRollbackMove) {
          promoteCalls += 1;
          if (promoteCalls === 3) {
            throw new Error('EBUSY: injected mid-promotion rename failure');
          }
        }
        return fs.renameSync(src, dest);
      },
    };

    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          exePath,
          version: '2.3.0', // Same version: tests existing same-named files backup & rollback!
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('NEW_LITE_SHOULD_ROLLBACK'));
            return { tutorialCount: 2 };
          },
          buildExtZip: ({ zipPath }) => {
            fs.writeFileSync(zipPath, Buffer.from('NEW_EXT_SHOULD_ROLLBACK'));
          },
          assertCleanZipFn: () => ['智枢/Axon.exe'],
          verifyExtZipFn: () => ['智枢-网页桥扩展/chromium/manifest.json'],
          fsOps: faultFs,
          logger: silentLogger,
        }),
      /injected mid-promotion rename failure/,
    );

    assert.equal(hasStagingDir(outDir), false, 'staging dir must be cleaned after rollback');
    assert.deepEqual(listDirFiles(outDir), beforeFiles, 'outDir file set must match prior batch after rollback');
    assert.equal(fs.readFileSync(path.join(outDir, seeded.oldLite), 'utf8'), beforeLite, 'original lite zip must be restored');
    assert.equal(fs.readFileSync(path.join(outDir, seeded.oldExt), 'utf8'), beforeExt, 'original ext zip must be restored');
    assert.equal(fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8'), beforeSums, 'original SHA256SUMS.txt must be untouched');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('WO-01C workflow verification: accepts frozen pnpm exec tauri build and rejects all security/CI regressions', () => {
  const root = fileURLToPath(new URL('..', import.meta.url));
  const realReleaseWf = fs.readFileSync(path.join(root, '.github/workflows/release.yml'), 'utf8');
  const realMacWf = fs.readFileSync(path.join(root, '.github/workflows/build-mac.yml'), 'utf8');

  // Positive: current repo workflows pass
  verifyWorkflowContracts({ wf: realReleaseWf, macWf: realMacWf });

  // Negative 1: feature mismatch (personal-gateways enabled or private-ext removed)
  assert.throws(
    () =>
      verifyWorkflowContracts({
        wf: realReleaseWf.replace('private-ext', 'personal-gateways'),
        macWf: realMacWf,
      }),
    /personal-gateways|public features/,
  );

  // Negative 2: missing public config in tauri build
  assert.throws(
    () =>
      verifyWorkflowContracts({
        wf: realReleaseWf.replaceAll('--config src-tauri/tauri.public.conf.json', '--config src-tauri/tauri.conf.json'),
        macWf: realMacWf,
      }),
    /tauri\.public\.conf\.json/,
  );

  // Negative 3: missing binary privacy scan
  assert.throws(
    () =>
      verifyWorkflowContracts({
        wf: realReleaseWf.replace(/node scripts\/scan_binary_privacy\.mjs[^\n]*/, 'echo skipped'),
        macWf: realMacWf,
      }),
    /scan_binary_privacy\.mjs/,
  );

  // Negative 4: upload before binary privacy scan
  const scanLineMatch = realReleaseWf.match(/^\s*node scripts\/scan_binary_privacy\.mjs.*$/m);
  assert.ok(scanLineMatch);
  const uploadBeforeScanWf = realReleaseWf.replace(scanLineMatch[0], '          echo moved')
    + `\n      - name: Late scan\n        shell: bash\n        run: |\n${scanLineMatch[0]}\n`;
  assert.throws(
    () => verifyWorkflowContracts({ wf: uploadBeforeScanWf, macWf: realMacWf }),
    /strictly BEFORE tauri-apps\/tauri-action/,
  );

  // Negative 5: missing Windows concurrency guard (-j 2) on cargo test
  assert.throws(
    () =>
      verifyWorkflowContracts({
        wf: realReleaseWf.replace('cargo test -j 2 -- --test-threads=4', 'cargo test -- --test-threads=4'),
        macWf: realMacWf,
      }),
    /limit concurrency with "-j 2"/,
  );

  // Negative 6: silent fallback or second --no-save install regression
  assert.throws(
    () =>
      verifyWorkflowContracts({
        wf: realReleaseWf.replace('pnpm install --frozen-lockfile', 'npm ci || npm install'),
        macWf: realMacWf,
      }),
    /frozen-lockfile|silent npm fallback/,
  );
  assert.throws(
    () =>
      verifyWorkflowContracts({
        wf: realReleaseWf,
        macWf: realMacWf.replace('pnpm install --frozen-lockfile', 'pnpm install --frozen-lockfile\n          npm install --no-save @tauri-apps/cli@2.12'),
      }),
    /--no-save|frozen-lockfile/,
  );
});

test('v2.6.0 split-edition packaging: detectBinaryEdition, SHA256SUMS split listing, and edition mismatch rejection', () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'axon-split-pkg-'));
  try {
    const outDir = path.join(dir, 'release-dist');
    fs.mkdirSync(outDir, { recursive: true });
    const liteExe = path.join(dir, 'Axon-lite.exe');
    const fullExe = path.join(dir, 'Axon-full.exe');
    const noMarkerExe = path.join(dir, 'Axon-none.exe');
    const bothMarkerExe = path.join(dir, 'Axon-both.exe');

    const liteBytes = Buffer.concat([Buffer.from('MZ-LITE-PAYLOAD-'), Buffer.from('AXON_BUILD_EDITION=lite\0')]);
    const fullBytes = Buffer.concat([Buffer.from('MZ-FULL-PAYLOAD-'), Buffer.from('AXON_BUILD_EDITION=full\0')]);
    fs.writeFileSync(liteExe, liteBytes);
    fs.writeFileSync(fullExe, fullBytes);
    fs.writeFileSync(noMarkerExe, Buffer.from('MZ-NO-MARKER'));
    fs.writeFileSync(
      bothMarkerExe,
      Buffer.concat([Buffer.from('AXON_BUILD_EDITION=lite\0'), Buffer.from('AXON_BUILD_EDITION=full\0')]),
    );

    assert.equal(detectBinaryEdition(liteExe), 'lite');
    assert.equal(detectBinaryEdition(fullExe), 'full');
    assert.equal(detectBinaryEdition(noMarkerExe), null);
    assert.equal(detectBinaryEdition(bothMarkerExe), null);

    // Reject swapped editions
    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          liteExePath: fullExe,
          fullExePath: liteExe,
          version: '2.6.0',
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: () => {},
          buildExtZip: () => {},
          assertCleanZipFn: () => [],
          verifyExtZipFn: () => [],
          logger: silentLogger,
        }),
      /EDITION MISMATCH.*lite binary.*detected full/,
    );

    // Reject missing marker
    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          liteExePath: noMarkerExe,
          fullExePath: fullExe,
          version: '2.6.0',
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: () => {},
          buildExtZip: () => {},
          assertCleanZipFn: () => [],
          verifyExtZipFn: () => [],
          logger: silentLogger,
        }),
      /EDITION MISMATCH.*detected null/,
    );

    // Reject ambiguous dual-marker binary
    assert.throws(
      () =>
        packageStagedBatch({
          outDir,
          liteExePath: liteExe,
          fullExePath: bothMarkerExe,
          version: '2.6.0',
          litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
          buildLiteZip: () => {},
          buildExtZip: () => {},
          assertCleanZipFn: () => [],
          verifyExtZipFn: () => [],
          logger: silentLogger,
        }),
      /EDITION MISMATCH.*full binary.*detected null/,
    );

    // Positive split-edition run writes Axon-lite.exe and Axon-full.exe + both ZIPs in SHA256SUMS.txt
    const usedLite = [];
    const usedFull = [];
    const res = packageStagedBatch({
      outDir,
      liteExePath: liteExe,
      fullExePath: fullExe,
      version: '2.6.0',
      litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
      buildLiteZip: ({ zipPath, exePath }) => {
        usedLite.push(exePath);
        fs.writeFileSync(zipPath, Buffer.from('LITE_ZIP_OK'));
        return { tutorialCount: 1 };
      },
      buildExtZip: ({ zipPath }) => {
        fs.writeFileSync(zipPath, Buffer.from('EXT_ZIP_OK'));
      },
      buildFullZip: ({ zipPath, exePath }) => {
        usedFull.push(exePath);
        fs.writeFileSync(zipPath, Buffer.from('FULL_ZIP_OK'));
        return { hasWebquotaBin: false };
      },
      assertCleanZipFn: () => ['智枢/Axon.exe'],
      verifyExtZipFn: () => ['智枢-网页桥扩展/chromium/manifest.json'],
      verifyFullZipFn: () => ['智枢/Axon.exe'],
      logger: silentLogger,
    });
    assert.equal(res.splitEdition, true);
    assert.deepEqual(usedLite, [liteExe]);
    assert.deepEqual(usedFull, [fullExe]);

    const sumsText = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');
    assert.match(sumsText, new RegExp(`${sha256File(liteExe)}  Axon-lite\\.exe`));
    assert.match(sumsText, new RegExp(`${sha256File(fullExe)}  Axon-full\\.exe`));
    assert.match(sumsText, /智枢-v2\.6\.0-Windows轻量精简版\.zip/);
    assert.match(sumsText, /智枢-v2\.6\.0-Windows开箱即用版\.zip/);
    assert.doesNotMatch(sumsText, /  Axon\.exe\r?\n/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('v2.6.0 FORBIDDEN_PATTERNS block rules drafts, backups, tx logs, multi-instance registries, owner markers, and prompts/', () => {
  const baseEntries = [
    '智枢/Axon.exe',
    '智枢/portable.flag',
    '智枢/使用说明.txt',
    '智枢/THIRD_PARTY_NOTICES.md',
    '智枢/docs/新手教程/1-快速上手.txt',
  ];
  assertEntriesClean(baseEntries, 'clean.zip', { allowCloudflaredBin: false, allowExtensionDir: false });

  const forbiddenSamples = [
    ['agent_rules_draft.json', '智枢/agent_rules_draft.json'],
    ['agent_rules_backups', '智枢/agent_rules_backups/snap-1.md'],
    ['agent_rules_tx', '智枢/agent_rules_tx/tx-1.json'],
    ['multi_instances.json', '智枢/multi_instances.json'],
    ['.axon-instance-owner.json', '智枢/.axon-instance-owner.json'],
    ['prompts_dir', '智枢/prompts/system.md'],
  ];
  for (const [ruleName, badEntry] of forbiddenSamples) {
    assert.throws(
      () => assertEntriesClean([...baseEntries, badEntry], 'leaky.zip'),
      new RegExp(`PRIVACY VIOLATION \\(${ruleName.replace(/\./g, '\\.')}\\)`),
      `expected ${badEntry} to trigger ${ruleName}`,
    );
  }
});

test('unified full-only packaging emits ONLY the single Windows开箱即用版.zip and cleans old lite/ext ZIPs', () => {
  const { dir, outDir, exePath } = makeTempWorkspace('unified-full-only-');
  try {
    const seeded = seedExistingSuccessfulBatch(outDir, '2.6.0');
    const fullBytes = Buffer.from('UNIFIED_FULL_ALL_IN_ONE_ZIP');

    const res = packageStagedBatch({
      outDir,
      exePath,
      version: '2.6.0',
      litePolicy: liteSizePolicy(['--public-dist'], {}, MAX_LITE_ZIP_BYTES),
      buildLiteZip: null,
      buildExtZip: null,
      buildFullZip: ({ zipPath }) => {
        fs.writeFileSync(zipPath, fullBytes);
        return { hasWebquotaBin: false, hasCloudflared: true };
      },
      assertCleanZipFn: () => ['智枢/Axon.exe'],
      verifyFullZipFn: () => [
        '智枢/Axon.exe',
        '智枢/portable.flag',
        '智枢/使用说明.txt',
        '智枢/THIRD_PARTY_NOTICES.md',
        '智枢/智枢-网页桥扩展/chromium/manifest.json',
        '智枢/智枢-网页桥扩展/firefox/manifest.json',
        '智枢/docs/新手教程/1-先看我.webp',
        '智枢/data/bin/cloudflared.exe',
      ],
      logger: silentLogger,
    });

    assert.equal(res.liteZipName, null);
    assert.equal(res.extZipName, null);
    assert.equal(res.fullZipName, '智枢-v2.6.0-Windows开箱即用版.zip');
    assert.equal(res.fullZipBytes, fullBytes.length);
    assert.deepEqual(res.artifactNames, [
      '智枢-v2.6.0-Windows开箱即用版.zip',
      '智枢-v2.6.0-Windows开箱即用版.zip.sha256',
    ]);

    // Old lite/ext/legacy zips are cleaned up; ASSET_REPORT is preserved.
    assert.equal(fs.existsSync(path.join(outDir, seeded.oldLite)), false);
    assert.equal(fs.existsSync(path.join(outDir, seeded.oldExt)), false);
    assert.equal(fs.existsSync(path.join(outDir, seeded.legacyOld)), false);
    assert.equal(fs.existsSync(path.join(outDir, seeded.keepReport)), true);
    assert.equal(fs.existsSync(path.join(outDir, '智枢-v2.6.0-Windows开箱即用版.zip')), true);

    const sumsText = fs.readFileSync(path.join(outDir, 'SHA256SUMS.txt'), 'utf8');
    assert.match(sumsText, /智枢-v2\.6\.0-Windows开箱即用版\.zip/);
    assert.doesNotMatch(sumsText, /轻量精简版/);
    assert.doesNotMatch(sumsText, /网页桥扩展\.zip/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

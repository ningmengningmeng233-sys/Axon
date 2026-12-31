import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  buildUnsignedUpdateManifest,
  buildUnsignedUpdateManifestV2,
  canonicalizeJson,
  discoverReleaseDistAsset,
  discoverReleaseDistDualAssets,
  extractRawEd25519PublicKey,
  selectVerifiedUpdateAsset,
  signUpdateManifestObject,
  simulateLegacyV251ManifestBehavior,
  validateUnsignedUpdateManifest,
  verifyUpdateManifestObject,
} from './build_update_manifest.mjs';

const SCRIPT_PATH = fileURLToPath(new URL('./build_update_manifest.mjs', import.meta.url));
const REPO_ROOT = path.resolve(path.dirname(SCRIPT_PATH), '..');

function makeTempDir(prefix = 'axon-upd-manifest-') {
  return fs.mkdtempSync(path.join(os.tmpdir(), prefix));
}

function genEd25519Pair() {
  return crypto.generateKeyPairSync('ed25519', {
    publicKeyEncoding: { type: 'spki', format: 'pem' },
    privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
  });
}

test('v1 compatibility: discovers release-dist ZIP + SHA-256 and signs/verifies across key formats', (t) => {
  const distDir = makeTempDir();
  t.after(() => fs.rmSync(distDir, { recursive: true, force: true }));

  const zipName = '智枢-v2.4.0-Windows轻量精简版.zip';
  const zipPayload = Buffer.from('PK\x03\x04FAKE_AXON_PORTABLE_ZIP_PAYLOAD_V240');
  const zipShaUpper = crypto.createHash('sha256').update(zipPayload).digest('hex').toUpperCase();
  fs.writeFileSync(path.join(distDir, zipName), zipPayload);
  fs.writeFileSync(path.join(distDir, `${zipName}.sha256`), `${zipShaUpper}  ${zipName}\r\n`, 'utf8');
  fs.writeFileSync(path.join(distDir, '智枢-网页桥扩展.zip'), Buffer.from('EXT_ZIP'));
  fs.writeFileSync(path.join(distDir, 'SHA256SUMS.txt'), `${zipShaUpper}  ${zipName}\r\n`, 'utf8');

  const discovered = discoverReleaseDistAsset(distDir);
  assert.equal(discovered.fileName, zipName);
  assert.equal(discovered.version, '2.4.0');
  assert.equal(discovered.sha256, zipShaUpper.toLowerCase());
  assert.equal(discovered.size, zipPayload.length);

  const unsigned = buildUnsignedUpdateManifest({
    distDir,
    notes: '阶段二绿色版安全自升级发布。',
    publishedAt: '2026-12-27T10:00:00Z',
  });
  assert.equal(unsigned.schema_version, 1);
  assert.equal(unsigned.version, '2.4.0');
  assert.equal(unsigned.assets.windows_x64.sha256, zipShaUpper.toLowerCase());
  assert.equal(unsigned.assets.windows_x64.size, zipPayload.length);
  assert.equal(unsigned.assets.windows_x64.asset_kind, 'zip');

  const { publicKey, privateKey } = genEd25519Pair();
  const { publicKey: wrongPub } = genEd25519Pair();
  const signed = signUpdateManifestObject(unsigned, privateKey);

  const raw32 = extractRawEd25519PublicKey(publicKey);
  assert.equal(verifyUpdateManifestObject(signed, publicKey), true);
  assert.equal(verifyUpdateManifestObject(signed, raw32.toString('base64')), true);
  assert.equal(verifyUpdateManifestObject(signed, raw32.toString('hex')), true);
  assert.equal(verifyUpdateManifestObject(signed, wrongPub), false);

  const shuffled = {
    signature: signed.signature,
    notes: signed.notes,
    assets: {
      windows_x64: {
        asset_kind: 'zip',
        size: zipPayload.length,
        sha256: signed.assets.windows_x64.sha256,
        url: signed.assets.windows_x64.url,
      },
    },
    channel: signed.channel,
    published_at: signed.published_at,
    min_version: signed.min_version,
    version: signed.version,
    schema_version: 1,
  };
  assert.equal(canonicalizeJson(shuffled, true), canonicalizeJson(signed, true));
  assert.equal(verifyUpdateManifestObject(shuffled, publicKey), true);
  assert.equal(verifyUpdateManifestObject({ ...signed, version: '2.4.1' }, publicKey), false);
});

test('v2 dual-track: discovers Lite & Full ZIPs, omits top-level download_url and generic keys, and verifies exact edition match', (t) => {
  const distDir = makeTempDir('axon-upd-v2-');
  t.after(() => fs.rmSync(distDir, { recursive: true, force: true }));

  const liteName = '智枢-v2.6.0-Windows轻量精简版.zip';
  const fullName = '智枢-v2.6.0-Windows开箱即用版.zip';
  const macName = '智枢-v2.6.0-macOS通用版-便携压缩包.zip';
  const liteBytes = Buffer.from('PK\x03\x04LITE_V260_BYTES');
  const fullBytes = Buffer.from('PK\x03\x04FULL_V260_BYTES_LONGER');
  const macBytes = Buffer.from('PK\x03\x04MAC_ARM64_FULL_V260');
  const liteSha = crypto.createHash('sha256').update(liteBytes).digest('hex').toUpperCase();
  const fullSha = crypto.createHash('sha256').update(fullBytes).digest('hex').toUpperCase();
  const macSha = crypto.createHash('sha256').update(macBytes).digest('hex').toUpperCase();

  fs.writeFileSync(path.join(distDir, liteName), liteBytes);
  fs.writeFileSync(path.join(distDir, `${liteName}.sha256`), `${liteSha}  ${liteName}\r\n`, 'utf8');
  fs.writeFileSync(path.join(distDir, fullName), fullBytes);
  fs.writeFileSync(path.join(distDir, `${fullName}.sha256`), `${fullSha}  ${fullName}\r\n`, 'utf8');
  fs.writeFileSync(path.join(distDir, macName), macBytes);
  fs.writeFileSync(path.join(distDir, '智枢-网页桥扩展.zip'), Buffer.from('EXT_IGNORE'));
  fs.writeFileSync(
    path.join(distDir, 'SHA256SUMS.txt'),
    `${liteSha}  ${liteName}\r\n${fullSha}  ${fullName}\r\n${macSha}  ${macName}\r\n`,
    'utf8',
  );

  const discovered = discoverReleaseDistDualAssets(distDir, { version: '2.6.0' });
  assert.equal(discovered.windows_x64_lite.fileName, liteName);
  assert.equal(discovered.windows_x64_full.fileName, fullName);

  const unsigned = buildUnsignedUpdateManifestV2({
    distDir,
    version: '2.6.0',
    notes: '智枢 v2.6.0 双轨更新候选',
    publishedAt: '2026-12-31T08:00:00Z',
    macosArm64FullZip: path.join(distDir, macName),
  });
  assert.equal(unsigned.schema_version, 2);
  assert.equal('download_url' in unsigned, false);
  assert.equal('sha256' in unsigned, false);
  assert.equal('size' in unsigned, false);
  assert.equal('asset_kind' in unsigned, false);
  assert.equal('windows_x64' in unsigned.assets, false);
  assert.equal('default' in unsigned.assets, false);
  assert.equal('any' in unsigned.assets, false);

  assert.deepEqual(unsigned.assets.windows_x64_lite, {
    url: `https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/${encodeURIComponent(liteName)}`,
    sha256: liteSha.toLowerCase(),
    size: liteBytes.length,
    asset_kind: 'portable_zip',
    edition: 'lite',
    platform: 'windows',
    arch: 'x64',
  });
  assert.deepEqual(unsigned.assets.windows_x64_full, {
    url: `https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/${encodeURIComponent(fullName)}`,
    sha256: fullSha.toLowerCase(),
    size: fullBytes.length,
    asset_kind: 'portable_zip',
    edition: 'full',
    platform: 'windows',
    arch: 'x64',
  });
  assert.equal(unsigned.assets.macos_arm64_full.edition, 'full');
  assert.equal(unsigned.assets.macos_arm64_full.platform, 'macos');
  assert.equal(unsigned.assets.macos_arm64_full.arch, 'arm64');

  const { publicKey, privateKey } = genEd25519Pair();
  const signed = signUpdateManifestObject(unsigned, privateKey);
  assert.equal(verifyUpdateManifestObject(signed, publicKey), true);

  // Same-edition match succeeds
  const liteSel = selectVerifiedUpdateAsset(signed, publicKey, { platform: 'windows', arch: 'x64', edition: 'lite' });
  assert.equal(liteSel.ok, true);
  assert.equal(liteSel.key, 'windows_x64_lite');
  assert.equal(liteSel.asset.sha256, liteSha.toLowerCase());

  const fullSel = selectVerifiedUpdateAsset(signed, publicKey, { platform: 'windows', arch: 'x64', edition: 'full' });
  assert.equal(fullSel.ok, true);
  assert.equal(fullSel.key, 'windows_x64_full');
  assert.equal(fullSel.asset.sha256, fullSha.toLowerCase());

  // Unknown client edition rejected
  const unknownEd = selectVerifiedUpdateAsset(signed, publicKey, { platform: 'windows', arch: 'x64', edition: 'mystery' });
  assert.equal(unknownEd.ok, false);
  assert.equal(unknownEd.code, 'UNKNOWN_EDITION');

  // Tampered edition / size / signature rejected
  const tamperedEdition = {
    ...signed,
    assets: {
      ...signed.assets,
      windows_x64_lite: { ...signed.assets.windows_x64_lite, edition: 'full' },
    },
  };
  assert.equal(verifyUpdateManifestObject(tamperedEdition, publicKey), false);
  assert.equal(
    selectVerifiedUpdateAsset(tamperedEdition, publicKey, { platform: 'windows', arch: 'x64', edition: 'lite' }).ok,
    false,
  );

  const tamperedSize = {
    ...signed,
    assets: {
      ...signed.assets,
      windows_x64_full: { ...signed.assets.windows_x64_full, size: fullBytes.length + 1 },
    },
  };
  assert.equal(verifyUpdateManifestObject(tamperedSize, publicKey), false);

  // Legacy v2.5.1 client migration check: remind-only manual selection, no auto-replace fallback
  const legacySim = simulateLegacyV251ManifestBehavior(signed);
  assert.equal(legacySim.mode, 'remind_only_manual_pick');
  assert.equal(legacySim.autoApplyAllowed, false);
  assert.equal(legacySim.selectedAsset, null);
  assert.equal(legacySim.safeFromMisinstall, true);
});

test('v2 dual-track: cross-edition mismatch & missing asset rejection (no fallback)', (t) => {
  const distDir = makeTempDir('axon-upd-v2-partial-');
  t.after(() => fs.rmSync(distDir, { recursive: true, force: true }));

  const liteZip = path.join(distDir, '智枢-v2.6.0-Windows轻量精简版.zip');
  const fullZip = path.join(distDir, '智枢-v2.6.0-Windows开箱即用版.zip');
  fs.writeFileSync(liteZip, Buffer.from('LITE_ONLY'));
  fs.writeFileSync(fullZip, Buffer.from('FULL_ONLY'));

  // Without allowPartialAssets, omitting one Windows edition fails closed
  assert.throws(
    () => buildUnsignedUpdateManifestV2({ version: '2.6.0', liteZip, notes: 'partial' }),
    /requires both Windows editions.*windows_x64_full/,
  );

  const { publicKey, privateKey } = genEd25519Pair();

  // Lite-only manifest -> Full client MUST reject
  const liteOnly = signUpdateManifestObject(
    buildUnsignedUpdateManifestV2({ version: '2.6.0', liteZip, notes: 'lite only', allowPartialAssets: true }),
    privateKey,
  );
  const fullOnLite = selectVerifiedUpdateAsset(liteOnly, publicKey, { edition: 'full' });
  assert.equal(fullOnLite.ok, false);
  assert.equal(fullOnLite.code, 'MISSING_EDITION_ASSET');

  // Full-only manifest -> Lite client MUST reject
  const fullOnly = signUpdateManifestObject(
    buildUnsignedUpdateManifestV2({ version: '2.6.0', fullZip, notes: 'full only', allowPartialAssets: true }),
    privateKey,
  );
  const liteOnFull = selectVerifiedUpdateAsset(fullOnly, publicKey, { edition: 'lite' });
  assert.equal(liteOnFull.ok, false);
  assert.equal(liteOnFull.code, 'MISSING_EDITION_ASSET');
});

test('v2 validator rejects top-level download_url, generic fallback keys, and mismatched edition fields', () => {
  const baseV2 = {
    schema_version: 2,
    channel: 'public',
    version: '2.6.0',
    min_version: '2.0.0',
    published_at: '2026-12-31T08:00:00Z',
    release_url: 'https://github.com/ningmengningmeng233-sys/Axon-releases/releases/tag/v2.6.0',
    notes: 'dual',
    assets: {
      windows_x64_lite: {
        url: 'https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/lite.zip',
        sha256: 'a'.repeat(64),
        size: 1024,
        asset_kind: 'portable_zip',
        edition: 'lite',
        platform: 'windows',
        arch: 'x64',
      },
      windows_x64_full: {
        url: 'https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.6.0/full.zip',
        sha256: 'b'.repeat(64),
        size: 2048,
        asset_kind: 'portable_zip',
        edition: 'full',
        platform: 'windows',
        arch: 'x64',
      },
    },
  };
  validateUnsignedUpdateManifest(baseV2);

  // Reject top-level download_url & sha256
  assert.throws(
    () => validateUnsignedUpdateManifest({ ...baseV2, download_url: 'https://example.com/a.zip' }),
    /MUST NOT include top-level "download_url"/,
  );
  assert.throws(
    () => validateUnsignedUpdateManifest({ ...baseV2, sha256: 'c'.repeat(64) }),
    /MUST NOT include top-level "sha256"/,
  );

  // Reject generic fallback keys
  for (const badKey of ['windows_x64', 'default', 'any']) {
    assert.throws(
      () =>
        validateUnsignedUpdateManifest({
          ...baseV2,
          assets: {
            ...baseV2.assets,
            [badKey]: baseV2.assets.windows_x64_lite,
          },
        }),
      /MUST NOT contain generic fallback key/,
    );
  }

  // Reject key/edition mismatch
  assert.throws(
    () =>
      validateUnsignedUpdateManifest({
        ...baseV2,
        assets: {
          ...baseV2.assets,
          windows_x64_lite: { ...baseV2.assets.windows_x64_lite, edition: 'full' },
        },
      }),
    /does not match key edition/,
  );

  // Reject missing size
  const noSizeLite = { ...baseV2.assets.windows_x64_lite };
  delete noSizeLite.size;
  assert.throws(
    () => validateUnsignedUpdateManifest({ ...baseV2, assets: { windows_x64_lite: noSizeLite } }),
    /positive integer/,
  );
});

test('discoverReleaseDistAsset fails closed when SHA256SUMS.txt disagrees with actual ZIP bytes', (t) => {
  const distDir = makeTempDir();
  t.after(() => fs.rmSync(distDir, { recursive: true, force: true }));

  const zipName = '智枢-v2.4.0-Windows轻量精简版.zip';
  fs.writeFileSync(path.join(distDir, zipName), Buffer.from('ACTUAL_BYTES'));
  fs.writeFileSync(path.join(distDir, 'SHA256SUMS.txt'), `${'f'.repeat(64)}  ${zipName}\r\n`, 'utf8');

  assert.throws(
    () => discoverReleaseDistAsset(distDir),
    /SHA-256 mismatch against SHA256SUMS\.txt/,
  );
});

test('validateUnsignedUpdateManifest rejects plain HTTP URLs, bad semver, and non-integer sizes', () => {
  const base = {
    schema_version: 1,
    version: '2.4.0',
    min_version: '2.0.0',
    published_at: '2026-12-27T10:00:00Z',
    channel: 'public',
    notes: 'ok',
    assets: {
      windows_x64: {
        url: 'https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.4.0/axon.zip',
        sha256: 'a'.repeat(64),
        size: 1024,
        asset_kind: 'zip',
      },
    },
  };
  validateUnsignedUpdateManifest(base);

  assert.throws(
    () =>
      validateUnsignedUpdateManifest({
        ...base,
        assets: {
          windows_x64: { ...base.assets.windows_x64, url: 'http://127.0.0.1:8080/axon.zip' },
        },
      }),
    /https:\/\/ URL/,
  );
  assert.throws(
    () =>
      validateUnsignedUpdateManifest({
        ...base,
        assets: {
          windows_x64: { ...base.assets.windows_x64, size: 12.5 },
        },
      }),
    /positive integer/,
  );
  assert.throws(
    () => validateUnsignedUpdateManifest({ ...base, version: 'not-a-semver' }),
    /Invalid semver/,
  );
});

test('CLI refuses private keys inside repo and supports v2 --lite-zip/--full-zip sign + edition verify', (t) => {
  const extDir = makeTempDir();
  t.after(() => fs.rmSync(extDir, { recursive: true, force: true }));

  const insideRepoPriv = path.join(REPO_ROOT, 'scripts', '_forbidden_test_priv.pem');
  const blockedKeygen = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'keygen', '--out-priv', insideRepoPriv],
    { encoding: 'utf8' },
  );
  assert.equal(blockedKeygen.status, 2);
  assert.equal(fs.existsSync(insideRepoPriv), false);

  const outPriv = path.join(extDir, 'upd-priv.pem');
  const outPub = path.join(extDir, 'upd-pub.pem');
  const okKeygen = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'keygen', '--out-priv', outPriv, '--out-pub', outPub],
    { encoding: 'utf8' },
  );
  assert.equal(okKeygen.status, 0, okKeygen.stderr);

  const distDir = path.join(extDir, 'release-dist');
  fs.mkdirSync(distDir, { recursive: true });
  const litePath = path.join(distDir, '智枢-v2.6.0-Windows轻量精简版.zip');
  const fullPath = path.join(distDir, '智枢-v2.6.0-Windows开箱即用版.zip');
  fs.writeFileSync(litePath, Buffer.from('LITE_CLI_BYTES'));
  fs.writeFileSync(fullPath, Buffer.from('FULL_CLI_BYTES'));

  const signedOut = path.join(extDir, 'latest-v2.json');
  const signRes = spawnSync(
    process.execPath,
    [
      SCRIPT_PATH,
      'sign',
      '--version',
      '2.6.0',
      '--lite-zip',
      litePath,
      '--full-zip',
      fullPath,
      '--notes',
      '双轨签名发布',
      '--key',
      outPriv,
      '--out',
      signedOut,
    ],
    { encoding: 'utf8' },
  );
  assert.equal(signRes.status, 0, signRes.stderr);

  const v2Json = JSON.parse(fs.readFileSync(signedOut, 'utf8'));
  assert.equal(v2Json.schema_version, 2);
  assert.equal('download_url' in v2Json, false);
  assert.equal('windows_x64' in v2Json.assets, false);
  assert.ok(v2Json.assets.windows_x64_lite);
  assert.ok(v2Json.assets.windows_x64_full);

  const verifyLite = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'verify', '--in', signedOut, '--pub', outPub, '--edition', 'lite'],
    { encoding: 'utf8' },
  );
  assert.equal(verifyLite.status, 0, verifyLite.stderr);
  assert.match(verifyLite.stdout, /schema_version=2, asset=windows_x64_lite/);

  const verifyFull = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'verify', '--in', signedOut, '--pub', outPub, '--edition', 'full'],
    { encoding: 'utf8' },
  );
  assert.equal(verifyFull.status, 0, verifyFull.stderr);
  assert.match(verifyFull.stdout, /schema_version=2, asset=windows_x64_full/);
});

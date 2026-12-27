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
  canonicalizeJson,
  discoverReleaseDistAsset,
  extractRawEd25519PublicKey,
  signUpdateManifestObject,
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

test('buildUnsignedUpdateManifest discovers release-dist ZIP + SHA-256 and signs/verifies across key formats', (t) => {
  const distDir = makeTempDir();
  t.after(() => fs.rmSync(distDir, { recursive: true, force: true }));

  const zipName = '智枢-v2.4.0-Windows轻量精简版.zip';
  const zipPayload = Buffer.from('PK\x03\x04FAKE_AXON_PORTABLE_ZIP_PAYLOAD_V240');
  const zipShaUpper = crypto.createHash('sha256').update(zipPayload).digest('hex').toUpperCase();
  fs.writeFileSync(path.join(distDir, zipName), zipPayload);
  fs.writeFileSync(path.join(distDir, `${zipName}.sha256`), `${zipShaUpper}  ${zipName}\r\n`, 'utf8');
  // Extension attachment ZIP must be ignored when discovering main portable app ZIP
  fs.writeFileSync(path.join(distDir, '智枢-网页桥扩展.zip'), Buffer.from('EXT_ZIP'));
  fs.writeFileSync(
    path.join(distDir, 'SHA256SUMS.txt'),
    `${zipShaUpper}  ${zipName}\r\n`,
    'utf8',
  );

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
  assert.ok(
    unsigned.assets.windows_x64.url.startsWith(
      'https://github.com/ningmengningmeng233-sys/Axon-releases/releases/download/v2.4.0/',
    ),
  );

  const { publicKey, privateKey } = genEd25519Pair();
  const { publicKey: wrongPub } = genEd25519Pair();
  const signed = signUpdateManifestObject(unsigned, privateKey);

  const raw32 = extractRawEd25519PublicKey(publicKey);
  assert.equal(verifyUpdateManifestObject(signed, publicKey), true);
  assert.equal(verifyUpdateManifestObject(signed, raw32.toString('base64')), true);
  assert.equal(verifyUpdateManifestObject(signed, raw32.toString('hex')), true);
  assert.equal(verifyUpdateManifestObject(signed, wrongPub), false);

  // Shuffled key order produces identical canonical JSON and still verifies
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

  // Any mutation after signing MUST fail Ed25519 verification
  assert.equal(
    verifyUpdateManifestObject({ ...signed, version: '2.4.1' }, publicKey),
    false,
  );
  assert.equal(
    verifyUpdateManifestObject(
      {
        ...signed,
        assets: {
          windows_x64: {
            ...signed.assets.windows_x64,
            sha256: '0'.repeat(64),
          },
        },
      },
      publicKey,
    ),
    false,
  );
});

test('discoverReleaseDistAsset fails closed when SHA256SUMS.txt disagrees with actual ZIP bytes', (t) => {
  const distDir = makeTempDir();
  t.after(() => fs.rmSync(distDir, { recursive: true, force: true }));

  const zipName = '智枢-v2.4.0-Windows轻量精简版.zip';
  fs.writeFileSync(path.join(distDir, zipName), Buffer.from('ACTUAL_BYTES'));
  fs.writeFileSync(
    path.join(distDir, 'SHA256SUMS.txt'),
    `${'f'.repeat(64)}  ${zipName}\r\n`,
    'utf8',
  );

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
          windows_x64: {
            ...base.assets.windows_x64,
            url: 'http://127.0.0.1:8080/axon.zip',
          },
        },
      }),
    /https:\/\/ URL/,
  );

  assert.throws(
    () =>
      validateUnsignedUpdateManifest({
        ...base,
        assets: {
          windows_x64: {
            ...base.assets.windows_x64,
            size: 12.5,
          },
        },
      }),
    /positive integer/,
  );

  assert.throws(
    () => validateUnsignedUpdateManifest({ ...base, version: 'not-a-semver' }),
    /Invalid semver/,
  );
});

test('CLI refuses writing or reading private keys inside repository and supports --dry-run + verify', (t) => {
  const extDir = makeTempDir();
  t.after(() => fs.rmSync(extDir, { recursive: true, force: true }));

  // 1. keygen --out-priv inside repo MUST fail with exit code 2 and never create the file
  const insideRepoPriv = path.join(REPO_ROOT, 'scripts', '_forbidden_test_priv.pem');
  const blockedKeygen = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'keygen', '--out-priv', insideRepoPriv],
    { encoding: 'utf8' },
  );
  assert.equal(blockedKeygen.status, 2);
  assert.equal(fs.existsSync(insideRepoPriv), false);

  // 2. keygen outside repo succeeds, and sign + verify roundtrip succeeds via CLI
  const outPriv = path.join(extDir, 'upd-priv.pem');
  const outPub = path.join(extDir, 'upd-pub.pem');
  const okKeygen = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'keygen', '--out-priv', outPriv, '--out-pub', outPub],
    { encoding: 'utf8' },
  );
  assert.equal(okKeygen.status, 0, okKeygen.stderr);
  assert.equal(fs.existsSync(outPriv), true);
  assert.equal(fs.existsSync(outPub), true);

  const distDir = path.join(extDir, 'release-dist');
  fs.mkdirSync(distDir, { recursive: true });
  const zipName = '智枢-v2.4.0-Windows轻量精简版.zip';
  fs.writeFileSync(path.join(distDir, zipName), Buffer.from('PORTABLE_ZIP_BYTES'));

  // 3. --dry-run succeeds without requiring any signing key on disk
  const dryRun = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'sign', '--dist-dir', distDir, '--notes', 'Dry run test', '--dry-run'],
    { encoding: 'utf8' },
  );
  assert.equal(dryRun.status, 0, dryRun.stderr);
  const dryJson = JSON.parse(dryRun.stdout);
  assert.equal(dryJson.version, '2.4.0');
  assert.equal(typeof dryJson.signature, 'string');

  // 4. Real sign + verify CLI roundtrip
  const signedOut = path.join(extDir, 'latest.json');
  const signRes = spawnSync(
    process.execPath,
    [
      SCRIPT_PATH,
      'sign',
      '--dist-dir',
      distDir,
      '--notes',
      '正式签名发布',
      '--key',
      outPriv,
      '--out',
      signedOut,
    ],
    { encoding: 'utf8' },
  );
  assert.equal(signRes.status, 0, signRes.stderr);

  const verifyOk = spawnSync(
    process.execPath,
    [SCRIPT_PATH, 'verify', '--in', signedOut, '--pub', outPub],
    { encoding: 'utf8' },
  );
  assert.equal(verifyOk.status, 0, verifyOk.stderr);
  assert.match(verifyOk.stdout, /verify OK/);
});

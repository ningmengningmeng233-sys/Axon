import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { canonicalizeJson, extractRawEd25519PublicKey } from './sign_remote_config.mjs';

export { canonicalizeJson, extractRawEd25519PublicKey };

export const DEFAULT_RELEASES_REPO = 'ningmengningmeng233-sys/Axon-releases';
const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');
const SEMVER_RE =
  /^v?(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;
const V2_ASSET_KEY_RE = /^(windows|macos|linux)_(x64|arm64)_(lite|full)$/;
const V2_FORBIDDEN_TOP_LEVEL_KEYS = Object.freeze(['download_url', 'sha256', 'size', 'asset_kind']);
const V2_GENERIC_ASSET_KEYS = new Set([
  'windows_x64',
  'windows-x86_64',
  'win-x64',
  'windows',
  'macos_arm64',
  'macos_x64',
  'darwin-aarch64',
  'darwin-x86_64',
  'macos',
  'linux_x64',
  'linux-x86_64',
  'linux',
  'default',
  'any',
]);
const V2_ALLOWED_ASSET_KINDS = new Set(['portable_zip', 'zip', 'dmg']);

function publicKeyObjectFromRaw(raw32) {
  const der = Buffer.concat([ED25519_SPKI_PREFIX, raw32]);
  return crypto.createPublicKey({ key: der, format: 'der', type: 'spki' });
}

export function normalizeSemver(raw, fieldName = 'version') {
  if (typeof raw !== 'string' || !raw.trim()) {
    throw new Error(`Missing or empty ${fieldName}`);
  }
  const trimmed = raw.trim();
  if (!SEMVER_RE.test(trimmed)) {
    throw new Error(`Invalid semver in ${fieldName}: ${raw}`);
  }
  return trimmed.replace(/^[vV]/, '');
}

export function isAllowedAssetUrl(raw, { allowLoopbackHttp = false } = {}) {
  if (typeof raw !== 'string' || !raw.trim()) return false;
  try {
    const u = new URL(raw.trim());
    if (!u.hostname || u.username || u.password) return false;
    if (u.protocol === 'https:') return true;
    if (u.protocol === 'http:' && allowLoopbackHttp) {
      return (
        u.hostname === '127.0.0.1'
        || u.hostname === 'localhost'
        || u.hostname === '::1'
        || u.hostname === '[::1]'
      );
    }
    return false;
  } catch {
    return false;
  }
}

export function sha256FileLower(filePath) {
  const hash = crypto.createHash('sha256');
  hash.update(fs.readFileSync(filePath));
  return hash.digest('hex').toLowerCase();
}

function parseSha256MapFromLines(text) {
  const map = new Map();
  for (const rawLine of String(text || '').split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const m = line.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
    if (m) {
      map.set(m[2].trim(), m[1].toLowerCase());
    }
  }
  return map;
}

function inferVersionFromFileName(fileName) {
  const m = String(fileName).match(/-v([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)(?:-|\.|$)/);
  return m ? m[1] : null;
}

function verifyArtifactChecksums(filePath) {
  const absPath = path.resolve(filePath);
  if (!fs.existsSync(absPath) || !fs.statSync(absPath).isFile()) {
    throw new Error(`Release asset file not found: ${absPath}`);
  }
  const fileName = path.basename(absPath);
  const absDir = path.dirname(absPath);
  const stat = fs.statSync(absPath);
  if (stat.size <= 0) {
    throw new Error(`Release asset is empty: ${absPath}`);
  }
  const actualSha = sha256FileLower(absPath);

  const sidecarPath = `${absPath}.sha256`;
  if (fs.existsSync(sidecarPath)) {
    const sidecarMap = parseSha256MapFromLines(fs.readFileSync(sidecarPath, 'utf8'));
    const recorded = sidecarMap.get(fileName);
    if (!recorded || recorded !== actualSha) {
      throw new Error(
        `SHA-256 mismatch against ${path.basename(sidecarPath)}: recorded=${recorded || 'missing'}, actual=${actualSha}`,
      );
    }
  }

  const sumsPath = path.join(absDir, 'SHA256SUMS.txt');
  if (fs.existsSync(sumsPath)) {
    const sumsMap = parseSha256MapFromLines(fs.readFileSync(sumsPath, 'utf8'));
    if (sumsMap.has(fileName) && sumsMap.get(fileName) !== actualSha) {
      throw new Error(
        `SHA-256 mismatch against SHA256SUMS.txt for ${fileName}: recorded=${sumsMap.get(fileName)}, actual=${actualSha}`,
      );
    }
  }

  return { fileName, filePath: absPath, sha256: actualSha, size: stat.size };
}

function listCandidateZips(absDir) {
  const entries = fs.readdirSync(absDir, { withFileTypes: true });
  return entries
    .filter((ent) => ent.isFile() && ent.name.toLowerCase().endsWith('.zip'))
    .map((ent) => ent.name)
    .filter((name) => !name.includes('网页桥扩展') && !name.includes('伴侣扩展'));
}

function isLiteZipName(name) {
  return name.includes('轻量精简版') || /(?:^|[-_.])lite(?:[-_.]|$)/i.test(name);
}

function isFullZipName(name) {
  return name.includes('开箱即用版') || name.includes('完整版') || /(?:^|[-_.])full(?:[-_.]|$)/i.test(name);
}

/**
 * Discovers the primary portable ZIP inside `distDir` (default `release-dist/`) for v1 manifests,
 * computes its actual SHA-256 & byte size, and cross-checks against `.sha256` and `SHA256SUMS.txt`.
 */
export function discoverReleaseDistAsset(distDir, { version = null } = {}) {
  const absDir = path.resolve(distDir);
  if (!fs.existsSync(absDir) || !fs.statSync(absDir).isDirectory()) {
    throw new Error(`Release distribution directory not found: ${absDir}`);
  }

  const cleanVer = version ? normalizeSemver(version, 'version') : null;
  const zipCandidates = listCandidateZips(absDir);

  if (zipCandidates.length === 0) {
    throw new Error(`No portable application ZIP found in ${absDir}`);
  }

  let chosenName = null;
  if (cleanVer) {
    chosenName =
      zipCandidates.find((n) => n === `智枢-v${cleanVer}-Windows开箱即用版.zip`)
      || zipCandidates.find((n) => n.includes(`v${cleanVer}`) && n.includes('开箱即用版'))
      || zipCandidates.find((n) => n === `智枢-v${cleanVer}-Windows轻量精简版.zip`)
      || zipCandidates.find((n) => n.includes(`v${cleanVer}`) && n.includes('轻量精简版'))
      || zipCandidates.find((n) => n.includes(`v${cleanVer}`))
      || null;
    if (!chosenName) {
      throw new Error(
        `No ZIP matching version v${cleanVer} found in ${absDir} (found: ${zipCandidates.join(', ')})`,
      );
    }
  } else {
    chosenName =
      zipCandidates.find((n) => n.includes('Windows开箱即用版'))
      || zipCandidates.find((n) => n.includes('Windows轻量精简版'))
      || zipCandidates[0];
  }

  const resolvedVersion = cleanVer || inferVersionFromFileName(chosenName);
  if (!resolvedVersion) {
    throw new Error(
      `Cannot infer semver version from '${chosenName}'; pass --version <X.Y.Z> explicitly`,
    );
  }

  const info = verifyArtifactChecksums(path.join(absDir, chosenName));
  return {
    fileName: info.fileName,
    filePath: info.filePath,
    version: resolvedVersion,
    sha256: info.sha256,
    size: info.size,
    assetKind: 'zip',
  };
}

/**
 * Discovers dual-track Windows Lite & Full portable ZIPs (and optional macOS ZIPs) inside `distDir`.
 */
export function discoverReleaseDistDualAssets(distDir, { version = null } = {}) {
  const absDir = path.resolve(distDir);
  if (!fs.existsSync(absDir) || !fs.statSync(absDir).isDirectory()) {
    throw new Error(`Release distribution directory not found: ${absDir}`);
  }

  const cleanVer = version ? normalizeSemver(version, 'version') : null;
  const allZips = listCandidateZips(absDir);
  const verZips = cleanVer ? allZips.filter((n) => n.includes(`v${cleanVer}`)) : allZips;

  const isWinZip = (n) => /windows|win-x64|windows_x64/i.test(n) || (!/macos|darwin|linux/i.test(n));
  const liteCandidates = verZips.filter((n) => isWinZip(n) && isLiteZipName(n));
  const fullCandidates = verZips.filter((n) => isWinZip(n) && isFullZipName(n));

  if (liteCandidates.length > 1) {
    throw new Error(`Ambiguous Windows Lite ZIPs in ${absDir}: ${liteCandidates.join(', ')}`);
  }
  if (fullCandidates.length > 1) {
    throw new Error(`Ambiguous Windows Full ZIPs in ${absDir}: ${fullCandidates.join(', ')}`);
  }

  const liteInfo = liteCandidates[0] ? verifyArtifactChecksums(path.join(absDir, liteCandidates[0])) : null;
  const fullInfo = fullCandidates[0] ? verifyArtifactChecksums(path.join(absDir, fullCandidates[0])) : null;

  const inferredVer =
    cleanVer
    || (liteInfo ? inferVersionFromFileName(liteInfo.fileName) : null)
    || (fullInfo ? inferVersionFromFileName(fullInfo.fileName) : null);

  return {
    version: inferredVer,
    windows_x64_lite: liteInfo,
    windows_x64_full: fullInfo,
  };
}

function makeAssetUrl({ explicitUrl, fileName, cleanRepo, cleanTag }) {
  if (explicitUrl) return String(explicitUrl).trim();
  if (!fileName) return null;
  return `https://github.com/${cleanRepo}/releases/download/${cleanTag}/${encodeURIComponent(fileName)}`;
}

function buildV2AssetEntry({
  filePath = null,
  url = null,
  sha256 = null,
  size = null,
  assetKind = 'portable_zip',
  edition,
  platform,
  arch,
  cleanRepo,
  cleanTag,
}) {
  let resolvedSha = sha256 ? String(sha256).trim().toLowerCase() : null;
  let resolvedSize = size !== null && size !== undefined ? Number(size) : null;
  let fileName = null;
  if (filePath) {
    const info = verifyArtifactChecksums(filePath);
    fileName = info.fileName;
    resolvedSha = resolvedSha || info.sha256;
    resolvedSize = resolvedSize ?? info.size;
  }
  const finalUrl = makeAssetUrl({ explicitUrl: url, fileName, cleanRepo, cleanTag });
  if (!finalUrl) {
    throw new Error(`Missing download URL for ${platform}_${arch}_${edition}`);
  }
  return {
    url: finalUrl,
    sha256: resolvedSha || '',
    size: resolvedSize,
    asset_kind: assetKind || 'portable_zip',
    edition,
    platform,
    arch,
  };
}

/**
 * Builds an unsigned `schema_version: 2` dual-track update manifest.
 * Deliberately omits top-level `download_url`/`sha256` and generic fallback keys (`windows_x64`,
 * `default`, `any`) so legacy v2.5.1 clients fall back safely to remind-only manual selection.
 */
export function buildUnsignedUpdateManifestV2({
  distDir = null,
  version = null,
  minVersion = '2.0.0',
  notes = '',
  publishedAt = null,
  channel = 'public',
  repoSlug = DEFAULT_RELEASES_REPO,
  tag = null,
  releaseUrl = null,
  liteZip = null,
  fullZip = null,
  liteUrl = null,
  fullUrl = null,
  liteSha256 = null,
  fullSha256 = null,
  liteSize = null,
  fullSize = null,
  macosArm64FullZip = null,
  macosArm64FullUrl = null,
  macosX64FullZip = null,
  macosX64FullUrl = null,
  macosArm64LiteZip = null,
  macosArm64LiteUrl = null,
  macosX64LiteZip = null,
  macosX64LiteUrl = null,
  assetKind = 'portable_zip',
  allowPartialAssets = false,
  allowLoopbackHttp = false,
} = {}) {
  let resolvedVersion = version ? normalizeSemver(version, 'version') : null;
  let resolvedLiteZip = liteZip ? path.resolve(liteZip) : null;
  let resolvedFullZip = fullZip ? path.resolve(fullZip) : null;

  if (distDir && (!resolvedLiteZip || !resolvedFullZip)) {
    const discovered = discoverReleaseDistDualAssets(distDir, { version: resolvedVersion });
    resolvedVersion = resolvedVersion || discovered.version;
    if (!resolvedLiteZip && discovered.windows_x64_lite) {
      resolvedLiteZip = discovered.windows_x64_lite.filePath;
    }
    if (!resolvedFullZip && discovered.windows_x64_full) {
      resolvedFullZip = discovered.windows_x64_full.filePath;
    }
  }

  if (!resolvedVersion) {
    resolvedVersion =
      (resolvedLiteZip ? inferVersionFromFileName(path.basename(resolvedLiteZip)) : null)
      || (resolvedFullZip ? inferVersionFromFileName(path.basename(resolvedFullZip)) : null);
  }
  if (!resolvedVersion) {
    throw new Error('Missing release version for schema_version=2 manifest (pass --version <X.Y.Z>)');
  }

  const cleanMin = normalizeSemver(minVersion, 'min_version');
  const cleanTag = tag ? String(tag).trim() : `v${resolvedVersion}`;
  const cleanRepo = String(repoSlug || DEFAULT_RELEASES_REPO).trim().replace(/^\/+|\/+$/g, '');
  const finalReleaseUrl =
    releaseUrl ? String(releaseUrl).trim() : `https://github.com/${cleanRepo}/releases/tag/${cleanTag}`;

  const assets = {};
  const hasLiteSpec = Boolean(resolvedLiteZip || (liteUrl && liteSha256 && liteSize));
  const hasFullSpec = Boolean(resolvedFullZip || (fullUrl && fullSha256 && fullSize));

  if (!allowPartialAssets && (!hasLiteSpec || !hasFullSpec)) {
    const missing = [];
    if (!hasLiteSpec) missing.push('windows_x64_lite');
    if (!hasFullSpec) missing.push('windows_x64_full');
    throw new Error(
      `Dual-track schema_version=2 manifest requires both Windows editions (missing: ${missing.join(', ')})`,
    );
  }

  if (hasLiteSpec) {
    assets.windows_x64_lite = buildV2AssetEntry({
      filePath: resolvedLiteZip,
      url: liteUrl,
      sha256: liteSha256,
      size: liteSize,
      assetKind,
      edition: 'lite',
      platform: 'windows',
      arch: 'x64',
      cleanRepo,
      cleanTag,
    });
  }
  if (hasFullSpec) {
    assets.windows_x64_full = buildV2AssetEntry({
      filePath: resolvedFullZip,
      url: fullUrl,
      sha256: fullSha256,
      size: fullSize,
      assetKind,
      edition: 'full',
      platform: 'windows',
      arch: 'x64',
      cleanRepo,
      cleanTag,
    });
  }

  const optionalMacSpecs = [
    ['macos_arm64_lite', macosArm64LiteZip, macosArm64LiteUrl, 'macos', 'arm64', 'lite'],
    ['macos_arm64_full', macosArm64FullZip, macosArm64FullUrl, 'macos', 'arm64', 'full'],
    ['macos_x64_lite', macosX64LiteZip, macosX64LiteUrl, 'macos', 'x64', 'lite'],
    ['macos_x64_full', macosX64FullZip, macosX64FullUrl, 'macos', 'x64', 'full'],
  ];
  for (const [key, zipPath, url, platform, arch, edition] of optionalMacSpecs) {
    if (!zipPath && !url) continue;
    const extKind = zipPath && zipPath.toLowerCase().endsWith('.dmg') ? 'dmg' : assetKind;
    assets[key] = buildV2AssetEntry({
      filePath: zipPath ? path.resolve(zipPath) : null,
      url,
      assetKind: extKind,
      edition,
      platform,
      arch,
      cleanRepo,
      cleanTag,
    });
  }

  const manifest = {
    schema_version: 2,
    channel: String(channel || 'public').trim(),
    version: resolvedVersion,
    min_version: cleanMin,
    published_at: publishedAt || new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
    release_url: finalReleaseUrl,
    notes: String(notes ?? '').trim(),
    assets,
  };

  validateUnsignedUpdateManifest(manifest, { allowLoopbackHttp });
  return manifest;
}

export function buildUnsignedUpdateManifest({
  schemaVersion = 1,
  distDir = null,
  version = null,
  minVersion = '2.0.0',
  notes = '',
  publishedAt = null,
  channel = 'public',
  repoSlug = DEFAULT_RELEASES_REPO,
  tag = null,
  downloadUrl = null,
  sha256 = null,
  size = null,
  assetKind = 'zip',
  platformKey = 'windows_x64',
  allowLoopbackHttp = false,
  ...rest
} = {}) {
  if (schemaVersion === 2) {
    return buildUnsignedUpdateManifestV2({
      distDir,
      version,
      minVersion,
      notes,
      publishedAt,
      channel,
      repoSlug,
      tag,
      assetKind: assetKind === 'zip' ? 'portable_zip' : assetKind,
      allowLoopbackHttp,
      ...rest,
    });
  }

  let resolvedVersion = version ? normalizeSemver(version, 'version') : null;
  let resolvedSha = sha256 ? String(sha256).trim().toLowerCase() : null;
  let resolvedSize = size !== null && size !== undefined ? Number(size) : null;
  let resolvedFileName = null;
  let resolvedKind = assetKind || 'zip';

  if (distDir) {
    const discovered = discoverReleaseDistAsset(distDir, { version: resolvedVersion });
    resolvedVersion = discovered.version;
    resolvedSha = resolvedSha || discovered.sha256;
    resolvedSize = resolvedSize ?? discovered.size;
    resolvedFileName = discovered.fileName;
    resolvedKind = assetKind || discovered.assetKind;
  }

  if (!resolvedVersion) {
    throw new Error('Missing release version (provide --version or --dist-dir)');
  }
  const cleanMin = normalizeSemver(minVersion, 'min_version');
  const cleanTag = tag ? String(tag).trim() : `v${resolvedVersion}`;
  const cleanRepo = String(repoSlug || DEFAULT_RELEASES_REPO).trim().replace(/^\/+|\/+$/g, '');

  const finalUrl =
    downloadUrl
    || (resolvedFileName
      ? `https://github.com/${cleanRepo}/releases/download/${cleanTag}/${encodeURIComponent(resolvedFileName)}`
      : null);

  if (!finalUrl) {
    throw new Error('Missing asset download URL (provide --url or --dist-dir)');
  }

  const assetEntry = {
    url: finalUrl,
    sha256: resolvedSha || '',
    asset_kind: resolvedKind,
  };
  if (resolvedSize !== null && resolvedSize !== undefined) {
    assetEntry.size = resolvedSize;
  }

  const manifest = {
    schema_version: 1,
    version: resolvedVersion,
    min_version: cleanMin,
    published_at:
      publishedAt || new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
    channel: String(channel || 'public').trim(),
    notes: String(notes ?? '').trim(),
    assets: {
      [platformKey]: assetEntry,
    },
  };

  validateUnsignedUpdateManifest(manifest, { allowLoopbackHttp });
  return manifest;
}

export function validateUnsignedUpdateManifest(obj, { allowLoopbackHttp = false } = {}) {
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    throw new Error('Update manifest root must be a JSON object');
  }
  if (obj.schema_version !== 1 && obj.schema_version !== 2) {
    throw new Error(`Unsupported schema_version: ${obj.schema_version} (expected 1 or 2)`);
  }
  normalizeSemver(obj.version, 'version');
  if (obj.min_version !== undefined && obj.min_version !== null && obj.min_version !== '') {
    normalizeSemver(obj.min_version, 'min_version');
  }
  if (typeof obj.published_at !== 'string' || !obj.published_at.trim()) {
    throw new Error('Missing or invalid string field: published_at');
  }
  if (typeof obj.notes !== 'string') {
    throw new Error('Field notes must be a string');
  }
  if (!obj.assets || typeof obj.assets !== 'object' || Array.isArray(obj.assets)) {
    throw new Error('Missing or invalid assets object');
  }
  const entries = Object.entries(obj.assets);
  if (entries.length === 0) {
    throw new Error('assets object must contain at least one platform entry');
  }

  if (obj.schema_version === 2) {
    if (typeof obj.channel !== 'string' || !obj.channel.trim()) {
      throw new Error('schema_version=2 manifest requires non-empty channel');
    }
    for (const forbiddenKey of V2_FORBIDDEN_TOP_LEVEL_KEYS) {
      if (obj[forbiddenKey] !== undefined) {
        throw new Error(
          `schema_version=2 manifest MUST NOT include top-level "${forbiddenKey}" (breaks legacy v2.5.1 remind-only migration)`,
        );
      }
    }
    if (obj.release_url !== undefined && obj.release_url !== null && obj.release_url !== '') {
      if (!isAllowedAssetUrl(obj.release_url, { allowLoopbackHttp })) {
        throw new Error('release_url must be a clean https:// URL');
      }
    }
    for (const [key, asset] of entries) {
      if (V2_GENERIC_ASSET_KEYS.has(key)) {
        throw new Error(`schema_version=2 manifest MUST NOT contain generic fallback key "assets.${key}"`);
      }
      const keyMatch = key.match(V2_ASSET_KEY_RE);
      if (!keyMatch) {
        throw new Error(
          `schema_version=2 asset key "assets.${key}" must follow <platform>_<arch>_<edition> (e.g. windows_x64_lite)`,
        );
      }
      const [, expectedPlatform, expectedArch, expectedEdition] = keyMatch;
      if (!asset || typeof asset !== 'object' || Array.isArray(asset)) {
        throw new Error(`assets.${key} must be an object`);
      }
      if (!isAllowedAssetUrl(asset.url, { allowLoopbackHttp })) {
        throw new Error(`assets.${key}.url must be a clean https:// URL`);
      }
      if (typeof asset.sha256 !== 'string' || !/^[0-9a-fA-F]{64}$/.test(asset.sha256.trim())) {
        throw new Error(`assets.${key}.sha256 must be a 64-character hex digest`);
      }
      if (!Number.isInteger(asset.size) || asset.size <= 0) {
        throw new Error(`assets.${key}.size must be a positive integer`);
      }
      if (!V2_ALLOWED_ASSET_KINDS.has(asset.asset_kind)) {
        throw new Error(`assets.${key}.asset_kind must be one of ${[...V2_ALLOWED_ASSET_KINDS].join(', ')}`);
      }
      if (asset.edition !== expectedEdition) {
        throw new Error(`assets.${key}.edition (${asset.edition}) does not match key edition (${expectedEdition})`);
      }
      if (asset.platform !== expectedPlatform) {
        throw new Error(`assets.${key}.platform (${asset.platform}) does not match key platform (${expectedPlatform})`);
      }
      if (asset.arch !== expectedArch) {
        throw new Error(`assets.${key}.arch (${asset.arch}) does not match key arch (${expectedArch})`);
      }
    }
    return;
  }

  for (const [plat, asset] of entries) {
    if (!asset || typeof asset !== 'object' || Array.isArray(asset)) {
      throw new Error(`assets.${plat} must be an object`);
    }
    if (!isAllowedAssetUrl(asset.url, { allowLoopbackHttp })) {
      throw new Error(`assets.${plat}.url must be a clean https:// URL`);
    }
    if (typeof asset.sha256 !== 'string' || !/^[0-9a-fA-F]{64}$/.test(asset.sha256.trim())) {
      throw new Error(`assets.${plat}.sha256 must be a 64-character hex digest`);
    }
    if (asset.size !== undefined && asset.size !== null) {
      if (!Number.isInteger(asset.size) || asset.size <= 0) {
        throw new Error(`assets.${plat}.size must be a positive integer`);
      }
    }
    if (asset.asset_kind !== 'zip' && asset.asset_kind !== 'exe') {
      throw new Error(`assets.${plat}.asset_kind must be "zip" or "exe"`);
    }
  }
}

export function signUpdateManifestObject(obj, privateKeyPem, opts = {}) {
  validateUnsignedUpdateManifest(obj, opts);
  const canonical = canonicalizeJson(obj, true);
  const privKey = crypto.createPrivateKey(privateKeyPem);
  const sig = crypto.sign(null, Buffer.from(canonical, 'utf8'), privKey);
  const copy = { ...obj };
  delete copy.signature;
  return {
    ...copy,
    signature: sig.toString('base64'),
  };
}

export function verifyUpdateManifestObject(obj, publicKeyInput, opts = {}) {
  try {
    validateUnsignedUpdateManifest(obj, opts);
    if (typeof obj.signature !== 'string' || !obj.signature.trim()) {
      return false;
    }
    const sigRaw = obj.signature.trim();
    let sigBuf;
    if (/^[0-9a-fA-F]{128}$/.test(sigRaw)) {
      sigBuf = Buffer.from(sigRaw, 'hex');
    } else if (/^[A-Za-z0-9+/]{86}==$/.test(sigRaw)) {
      sigBuf = Buffer.from(sigRaw, 'base64');
      if (sigBuf.length !== 64 || sigBuf.toString('base64') !== sigRaw) {
        return false;
      }
    } else {
      return false;
    }
    if (sigBuf.length !== 64) {
      return false;
    }
    const rawPub = extractRawEd25519PublicKey(publicKeyInput);
    const pubKeyObj = publicKeyObjectFromRaw(rawPub);
    const canonical = canonicalizeJson(obj, true);
    return crypto.verify(null, Buffer.from(canonical, 'utf8'), pubKeyObj, sigBuf);
  } catch {
    return false;
  }
}

/**
 * Models strict v2.6.0 client asset selection with zero generic fallback:
 * verifies Ed25519 signature + schema + exact `(platform, arch, edition)` match.
 */
export function selectVerifiedUpdateAsset(
  manifest,
  publicKeyInput,
  { platform = 'windows', arch = 'x64', edition, allowLoopbackHttp = false } = {},
) {
  if (edition !== 'lite' && edition !== 'full') {
    return { ok: false, code: 'UNKNOWN_EDITION', reason: '客户端版别身份不明，拒绝自动升级' };
  }
  try {
    validateUnsignedUpdateManifest(manifest, { allowLoopbackHttp });
  } catch (err) {
    return { ok: false, code: 'SCHEMA_INVALID', reason: err instanceof Error ? err.message : String(err) };
  }
  if (!verifyUpdateManifestObject(manifest, publicKeyInput, { allowLoopbackHttp })) {
    return { ok: false, code: 'SIGNATURE_INVALID', reason: 'Ed25519 签名验证失败' };
  }
  if (manifest.schema_version === 2) {
    const exactKey = `${platform}_${arch}_${edition}`;
    const asset = manifest.assets[exactKey];
    if (!asset) {
      return {
        ok: false,
        code: 'MISSING_EDITION_ASSET',
        reason: `清单缺少精确匹配资产 ${exactKey}（严禁跨版或通用键回退）`,
      };
    }
    if (asset.edition !== edition || asset.platform !== platform || asset.arch !== arch) {
      return { ok: false, code: 'EDITION_MISMATCH', reason: `资产 ${exactKey} 与本机身份不一致` };
    }
    return { ok: true, code: 'OK', key: exactKey, asset, manifest };
  }
  const legacyKey = `${platform}_${arch}`;
  const legacyAsset = manifest.assets[legacyKey];
  if (!legacyAsset) {
    return { ok: false, code: 'MISSING_PLATFORM_ASSET', reason: `v1 清单缺少 ${legacyKey}` };
  }
  return { ok: true, code: 'OK', key: legacyKey, asset: legacyAsset, manifest };
}

/**
 * Models現网 `v2.5.1` (`manifest.rs` L389) behavior on receiving a `schema_version: 2` manifest:
 * rejects auto-apply and falls back safely to remind-only manual edition pick.
 */
export function simulateLegacyV251ManifestBehavior(manifest) {
  if (!manifest || typeof manifest !== 'object') {
    return { mode: 'error', autoApplyAllowed: false, selectedAsset: null };
  }
  if (manifest.schema_version !== 1) {
    const hasTopLevelFallback =
      manifest.download_url !== undefined || manifest.sha256 !== undefined;
    const hasGenericAssetKey =
      manifest.assets && typeof manifest.assets === 'object'
        ? Object.keys(manifest.assets).some((k) => V2_GENERIC_ASSET_KEYS.has(k))
        : false;
    return {
      mode: 'remind_only_manual_pick',
      autoApplyAllowed: false,
      selectedAsset: null,
      safeFromMisinstall: !hasTopLevelFallback && !hasGenericAssetKey,
      hasTopLevelFallback,
      hasGenericAssetKey,
    };
  }
  return {
    mode: 'auto_apply_v1',
    autoApplyAllowed: true,
    selectedAsset: manifest.assets?.windows_x64 || null,
  };
}

function parseArgs(argv) {
  const flags = {};
  const positional = [];
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a.startsWith('--')) {
      const eqIdx = a.indexOf('=');
      if (eqIdx > 2) {
        flags[a.slice(2, eqIdx)] = a.slice(eqIdx + 1);
      } else {
        const key = a.slice(2);
        const next = argv[i + 1];
        if (next !== undefined && !next.startsWith('--')) {
          flags[key] = next;
          i += 1;
        } else {
          flags[key] = true;
        }
      }
    } else {
      positional.push(a);
    }
  }
  return { cmd: positional[0] ?? '', flags };
}

function findRepoRoot(startDir) {
  let cur = path.resolve(startDir);
  for (let i = 0; i < 8; i += 1) {
    if (fs.existsSync(path.join(cur, '.git')) || fs.existsSync(path.join(cur, 'src-tauri'))) {
      return cur;
    }
    const parent = path.dirname(cur);
    if (parent === cur) break;
    cur = parent;
  }
  return path.resolve(startDir);
}

export function isInsideDir(targetPath, baseDir) {
  const normBase = path.resolve(baseDir);
  const normTarget = path.resolve(targetPath);
  const cmpBase = process.platform === 'win32' ? normBase.toLowerCase() : normBase;
  const cmpTarget = process.platform === 'win32' ? normTarget.toLowerCase() : normTarget;
  const rel = path.relative(cmpBase, cmpTarget);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function resolveSigningKeyFromFlagsOrEnv(flags, repoRoot) {
  if (typeof flags.key === 'string') {
    if (isInsideDir(flags.key, repoRoot)) {
      console.error(
        `REFUSED: --key (${path.resolve(flags.key)}) is inside repository (${repoRoot}). Signing private keys must NEVER reside inside the repo!`,
      );
      process.exit(2);
    }
    return fs.readFileSync(flags.key, 'utf8');
  }
  if (process.env.AXON_UPDATE_SIGNING_KEY) {
    return process.env.AXON_UPDATE_SIGNING_KEY;
  }
  if (process.env.AXON_UPDATE_SIGNING_KEY_FILE) {
    if (isInsideDir(process.env.AXON_UPDATE_SIGNING_KEY_FILE, repoRoot)) {
      console.error('REFUSED: AXON_UPDATE_SIGNING_KEY_FILE points inside repository!');
      process.exit(2);
    }
    return fs.readFileSync(process.env.AXON_UPDATE_SIGNING_KEY_FILE, 'utf8');
  }
  if (process.env.AXON_CONFIG_SIGNING_KEY) {
    return process.env.AXON_CONFIG_SIGNING_KEY;
  }
  if (process.env.AXON_CONFIG_SIGNING_KEY_FILE) {
    if (isInsideDir(process.env.AXON_CONFIG_SIGNING_KEY_FILE, repoRoot)) {
      console.error('REFUSED: AXON_CONFIG_SIGNING_KEY_FILE points inside repository!');
      process.exit(2);
    }
    return fs.readFileSync(process.env.AXON_CONFIG_SIGNING_KEY_FILE, 'utf8');
  }
  return '';
}

function writeFileAtomic(destPath, contentUtf8) {
  const abs = path.resolve(destPath);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  const tmp = `${abs}.tmp.${process.pid}.${crypto.randomBytes(4).toString('hex')}`;
  fs.writeFileSync(tmp, contentUtf8, 'utf8');
  fs.renameSync(tmp, abs);
}

function runCli() {
  const parsed = parseArgs(process.argv.slice(2));
  const flags = parsed.flags;
  const cmd =
    parsed.cmd
    || (flags['dry-run'] || flags['dist-dir'] || flags['lite-zip'] || flags['full-zip'] || flags.in
      ? 'sign'
      : '');
  const scriptDir = path.dirname(fileURLToPath(import.meta.url));
  const repoRoot = findRepoRoot(path.resolve(scriptDir, '..'));

  if (cmd === 'keygen') {
    const outPriv = typeof flags['out-priv'] === 'string' ? flags['out-priv'] : null;
    const outPub = typeof flags['out-pub'] === 'string' ? flags['out-pub'] : null;
    if (outPriv && isInsideDir(outPriv, repoRoot)) {
      console.error(
        `REFUSED: --out-priv (${path.resolve(outPriv)}) points inside repository (${repoRoot}). Store signing private keys outside the repo!`,
      );
      process.exit(2);
    }
    const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519', {
      publicKeyEncoding: { type: 'spki', format: 'pem' },
      privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
    });
    const raw32 = extractRawEd25519PublicKey(publicKey);
    const rustBytes = Array.from(raw32).join(', ');
    if (outPriv) {
      fs.mkdirSync(path.dirname(path.resolve(outPriv)), { recursive: true });
      fs.writeFileSync(outPriv, privateKey, { encoding: 'utf8', mode: 0o600 });
      console.error(`Wrote private key (KEEP SECRET, OUTSIDE REPO): ${path.resolve(outPriv)}`);
    } else {
      console.log('--- PRIVATE_KEY_PEM (SAVE OUTSIDE REPO, NEVER COMMIT) ---');
      console.log(privateKey.trimEnd());
    }
    if (outPub) {
      fs.mkdirSync(path.dirname(path.resolve(outPub)), { recursive: true });
      fs.writeFileSync(outPub, publicKey, 'utf8');
      console.error(`Wrote public key: ${path.resolve(outPub)}`);
    }
    console.log(`PUBLIC_KEY_RAW_BASE64=${raw32.toString('base64')}`);
    console.log(`RUST_EMBEDDED_PUBLIC_KEY=[${rustBytes}]`);
    return;
  }

  if (cmd === 'canonical') {
    if (typeof flags.in !== 'string') {
      console.error('Usage: build_update_manifest.mjs canonical --in <latest.json>');
      process.exit(2);
    }
    const obj = JSON.parse(fs.readFileSync(flags.in, 'utf8'));
    process.stdout.write(canonicalizeJson(obj, true));
    return;
  }

  if (cmd === 'sign') {
    const isDryRun = Boolean(flags['dry-run']);
    const allowLoopback = Boolean(flags['allow-loopback-http']);
    let unsignedObj;

    if (typeof flags.in === 'string') {
      unsignedObj = JSON.parse(fs.readFileSync(flags.in, 'utf8'));
      validateUnsignedUpdateManifest(unsignedObj, { allowLoopbackHttp: allowLoopback });
    } else {
      const distDir =
        typeof flags['dist-dir'] === 'string'
          ? path.resolve(flags['dist-dir'])
          : path.join(repoRoot, 'release-dist');
      const notes =
        typeof flags['notes-file'] === 'string'
          ? fs.readFileSync(flags['notes-file'], 'utf8')
          : typeof flags.notes === 'string'
            ? flags.notes
            : '';

      const explicitSchema = flags['schema-version'] !== undefined ? Number(flags['schema-version']) : null;
      const hasDualFlags = Boolean(
        flags['lite-zip']
        || flags['full-zip']
        || flags['macos-arm64-full-zip']
        || flags['macos-x64-full-zip']
        || flags['macos-arm64-lite-zip']
        || flags['macos-x64-lite-zip'],
      );
      let useV2 = explicitSchema === 2 || (explicitSchema !== 1 && hasDualFlags);
      if (!useV2 && explicitSchema === null && fs.existsSync(distDir) && fs.statSync(distDir).isDirectory()) {
        try {
          const dual = discoverReleaseDistDualAssets(distDir, {
            version: typeof flags.version === 'string' ? flags.version : null,
          });
          if (dual.windows_x64_lite && dual.windows_x64_full) {
            useV2 = true;
          }
        } catch {
          // Fall through to v1 or explicit validation error below
        }
      }

      if (useV2) {
        const explicitDistDir = typeof flags['dist-dir'] === 'string' ? distDir : null;
        unsignedObj = buildUnsignedUpdateManifestV2({
          distDir: hasDualFlags ? explicitDistDir : distDir,
          version: typeof flags.version === 'string' ? flags.version : null,
          minVersion: typeof flags['min-version'] === 'string' ? flags['min-version'] : '2.0.0',
          notes,
          publishedAt: typeof flags['published-at'] === 'string' ? flags['published-at'] : null,
          channel: typeof flags.channel === 'string' ? flags.channel : 'public',
          repoSlug: typeof flags.repo === 'string' ? flags.repo : DEFAULT_RELEASES_REPO,
          tag: typeof flags.tag === 'string' ? flags.tag : null,
          releaseUrl: typeof flags['release-url'] === 'string' ? flags['release-url'] : null,
          liteZip: typeof flags['lite-zip'] === 'string' ? flags['lite-zip'] : null,
          fullZip: typeof flags['full-zip'] === 'string' ? flags['full-zip'] : null,
          liteUrl: typeof flags['lite-url'] === 'string' ? flags['lite-url'] : null,
          fullUrl: typeof flags['full-url'] === 'string' ? flags['full-url'] : null,
          macosArm64FullZip:
            typeof flags['macos-arm64-full-zip'] === 'string' ? flags['macos-arm64-full-zip'] : null,
          macosArm64FullUrl:
            typeof flags['macos-arm64-full-url'] === 'string' ? flags['macos-arm64-full-url'] : null,
          macosX64FullZip:
            typeof flags['macos-x64-full-zip'] === 'string' ? flags['macos-x64-full-zip'] : null,
          macosX64FullUrl:
            typeof flags['macos-x64-full-url'] === 'string' ? flags['macos-x64-full-url'] : null,
          macosArm64LiteZip:
            typeof flags['macos-arm64-lite-zip'] === 'string' ? flags['macos-arm64-lite-zip'] : null,
          macosArm64LiteUrl:
            typeof flags['macos-arm64-lite-url'] === 'string' ? flags['macos-arm64-lite-url'] : null,
          macosX64LiteZip:
            typeof flags['macos-x64-lite-zip'] === 'string' ? flags['macos-x64-lite-zip'] : null,
          macosX64LiteUrl:
            typeof flags['macos-x64-lite-url'] === 'string' ? flags['macos-x64-lite-url'] : null,
          assetKind: typeof flags['asset-kind'] === 'string' ? flags['asset-kind'] : 'portable_zip',
          allowPartialAssets: Boolean(flags['allow-partial-assets']),
          allowLoopbackHttp: allowLoopback,
        });
      } else {
        unsignedObj = buildUnsignedUpdateManifest({
          schemaVersion: 1,
          distDir,
          version: typeof flags.version === 'string' ? flags.version : null,
          minVersion: typeof flags['min-version'] === 'string' ? flags['min-version'] : '2.0.0',
          notes,
          publishedAt: typeof flags['published-at'] === 'string' ? flags['published-at'] : null,
          channel: typeof flags.channel === 'string' ? flags.channel : 'public',
          repoSlug: typeof flags.repo === 'string' ? flags.repo : DEFAULT_RELEASES_REPO,
          tag: typeof flags.tag === 'string' ? flags.tag : null,
          downloadUrl: typeof flags.url === 'string' ? flags.url : null,
          assetKind: typeof flags['asset-kind'] === 'string' ? flags['asset-kind'] : 'zip',
          allowLoopbackHttp: allowLoopback,
        });
      }
    }

    let privPem = resolveSigningKeyFromFlagsOrEnv(flags, repoRoot);
    let dryRunPubPem = null;
    if (!privPem) {
      if (!isDryRun) {
        console.error(
          'Missing signing key: pass --key <outside-repo-priv.pem>, set AXON_UPDATE_SIGNING_KEY, or pass --dry-run',
        );
        process.exit(2);
      }
      const ephemeral = crypto.generateKeyPairSync('ed25519', {
        publicKeyEncoding: { type: 'spki', format: 'pem' },
        privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
      });
      privPem = ephemeral.privateKey;
      dryRunPubPem = ephemeral.publicKey;
      console.error('[DRY-RUN] Signed in memory with ephemeral Ed25519 keypair (no private key persisted)');
    }

    const signed = signUpdateManifestObject(unsignedObj, privPem, {
      allowLoopbackHttp: allowLoopback,
    });
    if (dryRunPubPem && !verifyUpdateManifestObject(signed, dryRunPubPem, { allowLoopbackHttp: allowLoopback })) {
      console.error('[DRY-RUN] Self-verification failed unexpectedly');
      process.exit(1);
    }

    const outText = `${JSON.stringify(signed, null, 2)}\n`;
    if (typeof flags.out === 'string' && !isDryRun) {
      writeFileAtomic(flags.out, outText);
      console.error(`Signed update manifest (schema_version=${signed.schema_version}) written to ${path.resolve(flags.out)}`);
    } else {
      process.stdout.write(outText);
    }
    return;
  }

  if (cmd === 'verify') {
    const inFile = flags.in;
    const pubInput = flags.pub;
    if (typeof inFile !== 'string' || typeof pubInput !== 'string') {
      console.error('Usage: build_update_manifest.mjs verify --in <latest.json> --pub <pub.pem|base64|hex>');
      process.exit(2);
    }
    const allowLoopback = Boolean(flags['allow-loopback-http']);
    const pubValue = fs.existsSync(pubInput) ? fs.readFileSync(pubInput, 'utf8') : pubInput;
    const obj = JSON.parse(fs.readFileSync(inFile, 'utf8'));
    if (typeof flags.edition === 'string') {
      const sel = selectVerifiedUpdateAsset(obj, pubValue, {
        platform: typeof flags.platform === 'string' ? flags.platform : 'windows',
        arch: typeof flags.arch === 'string' ? flags.arch : 'x64',
        edition: flags.edition,
        allowLoopbackHttp: allowLoopback,
      });
      if (sel.ok) {
        console.log(`verify OK (schema_version=${obj.schema_version}, asset=${sel.key})`);
        process.exit(0);
      }
      console.error(`verify FAILED (${sel.code}: ${sel.reason})`);
      process.exit(1);
    }
    const ok = verifyUpdateManifestObject(obj, pubValue, {
      allowLoopbackHttp: allowLoopback,
    });
    if (ok) {
      console.log(`verify OK (schema_version=${obj.schema_version})`);
      process.exit(0);
    }
    console.error('verify FAILED');
    process.exit(1);
  }

  console.error('Usage: build_update_manifest.mjs <keygen|sign|verify|canonical> [options]');
  process.exit(2);
}

const isMain =
  process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));
if (isMain) {
  runCli();
}

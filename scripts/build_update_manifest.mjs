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

/**
 * Discovers the primary portable ZIP inside `distDir` (default `release-dist/`),
 * computes its actual SHA-256 & byte size, and cross-checks against `.sha256` and `SHA256SUMS.txt`
 * when present so stale or corrupted artifacts fail closed.
 */
export function discoverReleaseDistAsset(distDir, { version = null } = {}) {
  const absDir = path.resolve(distDir);
  if (!fs.existsSync(absDir) || !fs.statSync(absDir).isDirectory()) {
    throw new Error(`Release distribution directory not found: ${absDir}`);
  }

  const cleanVer = version ? normalizeSemver(version, 'version') : null;
  const entries = fs.readdirSync(absDir, { withFileTypes: true });
  const zipCandidates = entries
    .filter((ent) => ent.isFile() && ent.name.toLowerCase().endsWith('.zip'))
    .map((ent) => ent.name)
    .filter((name) => !name.includes('网页桥扩展') && !name.includes('伴侣扩展'));

  if (zipCandidates.length === 0) {
    throw new Error(`No portable application ZIP found in ${absDir}`);
  }

  let chosenName = null;
  if (cleanVer) {
    chosenName =
      zipCandidates.find((n) => n === `智枢-v${cleanVer}-Windows轻量精简版.zip`)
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
      zipCandidates.find((n) => n.includes('Windows轻量精简版'))
      || zipCandidates[0];
  }

  const inferredVerMatch = chosenName.match(/-v([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-/);
  const resolvedVersion = cleanVer || (inferredVerMatch ? inferredVerMatch[1] : null);
  if (!resolvedVersion) {
    throw new Error(
      `Cannot infer semver version from '${chosenName}'; pass --version <X.Y.Z> explicitly`,
    );
  }

  const zipPath = path.join(absDir, chosenName);
  const stat = fs.statSync(zipPath);
  if (stat.size <= 0) {
    throw new Error(`Release ZIP is empty: ${zipPath}`);
  }
  const actualSha = sha256FileLower(zipPath);

  const sidecarPath = `${zipPath}.sha256`;
  if (fs.existsSync(sidecarPath)) {
    const sidecarMap = parseSha256MapFromLines(fs.readFileSync(sidecarPath, 'utf8'));
    const recorded = sidecarMap.get(chosenName);
    if (!recorded || recorded !== actualSha) {
      throw new Error(
        `SHA-256 mismatch against ${path.basename(sidecarPath)}: recorded=${recorded || 'missing'}, actual=${actualSha}`,
      );
    }
  }

  const sumsPath = path.join(absDir, 'SHA256SUMS.txt');
  if (fs.existsSync(sumsPath)) {
    const sumsMap = parseSha256MapFromLines(fs.readFileSync(sumsPath, 'utf8'));
    if (sumsMap.has(chosenName) && sumsMap.get(chosenName) !== actualSha) {
      throw new Error(
        `SHA-256 mismatch against SHA256SUMS.txt for ${chosenName}: recorded=${sumsMap.get(chosenName)}, actual=${actualSha}`,
      );
    }
  }

  return {
    fileName: chosenName,
    filePath: zipPath,
    version: resolvedVersion,
    sha256: actualSha,
    size: stat.size,
    assetKind: 'zip',
  };
}

export function buildUnsignedUpdateManifest({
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
} = {}) {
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
  if (obj.schema_version !== 1) {
    throw new Error(`Unsupported schema_version: ${obj.schema_version} (expected 1)`);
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
  const cmd = parsed.cmd || (flags['dry-run'] || flags['dist-dir'] || flags.in ? 'sign' : '');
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
      unsignedObj = buildUnsignedUpdateManifest({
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
      console.error(`Signed update manifest written to ${path.resolve(flags.out)}`);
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
    const ok = verifyUpdateManifestObject(obj, pubValue, {
      allowLoopbackHttp: allowLoopback,
    });
    if (ok) {
      console.log('verify OK');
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

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

/**
 * Deterministic canonical JSON serialization matching Rust `canonicalize_json_value` byte-for-byte:
 * - Root must be an object; top-level `signature` is stripped when `isRoot === true`
 * - Rejects non-integer numbers (floats, NaN, Infinity)
 * - Object keys sorted by UTF-16 code unit order (`a < b ? -1 : a > b ? 1 : 0`)
 * - Compact UTF-8 output without escaping `/`
 */
export function canonicalizeJson(value, isRoot = true) {
  if (value === null) return 'null';
  if (typeof value === 'boolean') return value ? 'true' : 'false';
  if (typeof value === 'number') {
    if (!Number.isInteger(value)) {
      throw new Error('Only integer numbers are allowed in signed remote config');
    }
    return String(value);
  }
  if (typeof value === 'string') return JSON.stringify(value);
  if (Array.isArray(value)) {
    return `[${value.map((item) => canonicalizeJson(item, false)).join(',')}]`;
  }
  if (typeof value === 'object') {
    const keys = Object.keys(value)
      .filter((k) => !(isRoot && k === 'signature'))
      .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
    return `{${keys.map((k) => `${JSON.stringify(k)}:${canonicalizeJson(value[k], false)}`).join(',')}}`;
  }
  throw new Error(`Unsupported value type in remote config: ${typeof value}`);
}

export function extractRawEd25519PublicKey(pubInput) {
  const trimmed = String(pubInput).trim();
  if (trimmed.includes('BEGIN PUBLIC KEY')) {
    const keyObj = crypto.createPublicKey(trimmed);
    const der = keyObj.export({ type: 'spki', format: 'der' });
    if (der.length !== 44 || !der.subarray(0, 12).equals(ED25519_SPKI_PREFIX)) {
      throw new Error('Public key is not a valid Ed25519 SPKI key');
    }
    return der.subarray(12);
  }
  if (/^[0-9a-fA-F]{64}$/.test(trimmed)) {
    return Buffer.from(trimmed, 'hex');
  }
  const b64 = Buffer.from(trimmed, 'base64');
  if (b64.length === 32) {
    return b64;
  }
  if (b64.length === 44 && b64.subarray(0, 12).equals(ED25519_SPKI_PREFIX)) {
    return b64.subarray(12);
  }
  throw new Error('Unsupported Ed25519 public key format (expected PEM, 32B base64, or 64-hex)');
}

function publicKeyObjectFromRaw(raw32) {
  const der = Buffer.concat([ED25519_SPKI_PREFIX, raw32]);
  return crypto.createPublicKey({ key: der, format: 'der', type: 'spki' });
}

function isValidHttpsUrl(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return false;
  try {
    const u = new URL(raw.trim());
    return u.protocol === 'https:' && Boolean(u.hostname) && !u.username && !u.password;
  } catch {
    return false;
  }
}

export function validateUnsignedRemoteConfig(obj) {
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    throw new Error('Remote config root must be a JSON object');
  }
  if (obj.schema_version !== 1) {
    throw new Error(`Unsupported schema_version: ${obj.schema_version} (expected 1)`);
  }
  for (const field of ['published_at', 'latest_version', 'min_version', 'release_notes']) {
    if (typeof obj[field] !== 'string') {
      throw new Error(`Missing or invalid string field: ${field}`);
    }
  }
  if (!obj.downloads || typeof obj.downloads !== 'object' || Array.isArray(obj.downloads)) {
    throw new Error('Missing or invalid downloads object');
  }
  for (const osKey of ['windows', 'macos']) {
    if (obj.downloads[osKey] !== undefined && obj.downloads[osKey] !== null) {
      if (!isValidHttpsUrl(obj.downloads[osKey])) {
        throw new Error(`downloads.${osKey} must be a clean https:// URL`);
      }
    }
  }
  if (!obj.tools || typeof obj.tools !== 'object' || Array.isArray(obj.tools)) {
    throw new Error('Missing or invalid tools object');
  }
  for (const [toolId, meta] of Object.entries(obj.tools)) {
    if (!meta || typeof meta !== 'object' || Array.isArray(meta)) {
      throw new Error(`tools.${toolId} must be an object`);
    }
    if (meta.download_url !== undefined && meta.download_url !== null && meta.download_url !== '') {
      if (!isValidHttpsUrl(meta.download_url)) {
        throw new Error(`tools.${toolId}.download_url must be a clean https:// URL`);
      }
    }
  }
}

export function signRemoteConfigObject(obj, privateKeyPem) {
  validateUnsignedRemoteConfig(obj);
  const canonical = canonicalizeJson(obj, true);
  const privKey = crypto.createPrivateKey(privateKeyPem);
  const sig = crypto.sign(null, Buffer.from(canonical, 'utf8'), privKey);
  return {
    ...obj,
    signature: sig.toString('base64'),
  };
}

export function verifyRemoteConfigObject(obj, publicKeyInput) {
  try {
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
      return false;
    }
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

function isInsideDir(targetPath, baseDir) {
  const rel = path.relative(path.resolve(baseDir), path.resolve(targetPath));
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function runCli() {
  const { cmd, flags } = parseArgs(process.argv.slice(2));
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
    const inFile = flags.in;
    if (typeof inFile !== 'string') {
      console.error('Usage: sign_remote_config.mjs canonical --in <config.json>');
      process.exit(2);
    }
    const obj = JSON.parse(fs.readFileSync(inFile, 'utf8'));
    process.stdout.write(canonicalizeJson(obj, true));
    return;
  }

  if (cmd === 'sign') {
    const inFile = flags.in;
    if (typeof inFile !== 'string') {
      console.error('Usage: sign_remote_config.mjs sign --in <config.json> [--out <signed.json>] [--key <priv.pem>]');
      process.exit(2);
    }
    let privPem = '';
    if (typeof flags.key === 'string') {
      privPem = fs.readFileSync(flags.key, 'utf8');
    } else if (process.env.AXON_CONFIG_SIGNING_KEY) {
      privPem = process.env.AXON_CONFIG_SIGNING_KEY;
    } else if (process.env.AXON_CONFIG_SIGNING_KEY_FILE) {
      privPem = fs.readFileSync(process.env.AXON_CONFIG_SIGNING_KEY_FILE, 'utf8');
    } else if (process.env.LINGOHUB_CONFIG_SIGNING_KEY) {
      privPem = process.env.LINGOHUB_CONFIG_SIGNING_KEY;
    } else if (process.env.LINGOHUB_CONFIG_SIGNING_KEY_FILE) {
      privPem = fs.readFileSync(process.env.LINGOHUB_CONFIG_SIGNING_KEY_FILE, 'utf8');
    } else {
      console.error('Missing signing key: pass --key <priv.pem> or set AXON_CONFIG_SIGNING_KEY');
      process.exit(2);
    }
    const obj = JSON.parse(fs.readFileSync(inFile, 'utf8'));
    const signed = signRemoteConfigObject(obj, privPem);
    const outText = `${JSON.stringify(signed, null, 2)}\n`;
    if (typeof flags.out === 'string') {
      fs.writeFileSync(flags.out, outText, 'utf8');
      console.error(`Signed remote config written to ${path.resolve(flags.out)}`);
    } else {
      process.stdout.write(outText);
    }
    return;
  }

  if (cmd === 'verify') {
    const inFile = flags.in;
    const pubInput = flags.pub;
    if (typeof inFile !== 'string' || typeof pubInput !== 'string') {
      console.error('Usage: sign_remote_config.mjs verify --in <signed.json> --pub <pub.pem|base64|hex>');
      process.exit(2);
    }
    const pubValue = fs.existsSync(pubInput) ? fs.readFileSync(pubInput, 'utf8') : pubInput;
    const obj = JSON.parse(fs.readFileSync(inFile, 'utf8'));
    const ok = verifyRemoteConfigObject(obj, pubValue);
    if (ok) {
      console.log('verify OK');
      process.exit(0);
    }
    console.error('verify FAILED');
    process.exit(1);
  }

  console.error('Usage: sign_remote_config.mjs <keygen|sign|verify|canonical> [options]');
  process.exit(2);
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === path.resolve(fileURLToPath(import.meta.url));
if (isMain) {
  runCli();
}

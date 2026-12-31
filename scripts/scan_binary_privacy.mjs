import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const F_AI_BOUNDARY_RE = /f:[\\/]ai(?:[^a-z0-9_]|$)/i;
export const NINGMENG_EMAIL_RE = /ningmeng[a-z0-9._-]*@/i;

/**
 * Single Source of Truth (SSOT) binary privacy rules for public / external builds.
 * - `f:/ai` & `f:\ai` use strict boundary regex F_AI_BOUNDARY_RE so `f:/air` is never false-flagged.
 * - `startoken` covers both `startoken` and `startokenc1connect` without redundant duplicate hits.
 * - `publicOnly: true` rules are enabled by default and only skipped when explicitly auditing
 *   a non-public internal build (`includePublicDistRules: false`).
 */
export const PRIVACY_SCAN_RULES = Object.freeze([
  Object.freeze({ name: 'c:\\users\\', needle: 'c:\\users\\', publicOnly: false }),
  Object.freeze({ name: 'c:/users/', needle: 'c:/users/', publicOnly: false }),
  Object.freeze({ name: '/users/runner', needle: '/users/runner', publicOnly: false }),
  Object.freeze({ name: '/home/runner', needle: '/home/runner', publicOnly: false }),
  Object.freeze({ name: 'f:/ai', re: F_AI_BOUNDARY_RE, publicOnly: false }),
  Object.freeze({ name: 'target-lingoball', needle: 'target-lingoball', publicOnly: false }),
  Object.freeze({ name: 'e2e-test-hooks', needle: 'e2e-test-hooks', publicOnly: false }),
  Object.freeze({ name: 'startoken', needle: 'startoken', publicOnly: true }),
  Object.freeze({ name: 'hark账号指挥台', needle: 'hark账号指挥台', publicOnly: true }),
  Object.freeze({ name: 'hark-gateway', needle: 'hark-gateway', publicOnly: true }),
  Object.freeze({ name: 'cmdc-pak', needle: 'cmdc-pak', publicOnly: true }),
  Object.freeze({ name: 'cmdc-pool', needle: 'cmdc-pool', publicOnly: true }),
  Object.freeze({ name: 'magpie-codex', needle: 'magpie-codex', publicOnly: true }),
  Object.freeze({ name: 'magpie-windows-amd64', needle: 'magpie-windows-amd64', publicOnly: true }),
  Object.freeze({ name: 'haoran168', needle: 'haoran168', publicOnly: true }),
  Object.freeze({ name: 'dafeiyu', needle: 'dafeiyu', publicOnly: true }),
  Object.freeze({ name: 'ningmeng_email', re: NINGMENG_EMAIL_RE, publicOnly: true }),
]);

const GENERIC_CI_USERS_RE = /^(root|user|admin|runner|runneradmin|defaultaccount|guest)$/i;
const NON_ASCII_RE = /[^\x00-\x7f]/;
const RUNTIME_ENV_KEYS = ['CARGO_HOME', 'RUSTUP_HOME', 'CARGO_TARGET_DIR'];

export function getRuntimeUsernameNeedle() {
  try {
    const username = (os.userInfo().username || '').trim().toLowerCase();
    if (username.length >= 4 && !GENERIC_CI_USERS_RE.test(username)) {
      return username;
    }
  } catch {
    // Ignore environments without user passwd entry
  }
  return '';
}

function pushPathRuleVariants(out, ruleName, rawValue) {
  if (typeof rawValue !== 'string') return;
  const trimmed = rawValue.trim();
  if (trimmed.length < 4) return;
  const lower = trimmed.toLowerCase();
  const variants = new Set([lower, lower.replace(/\\/g, '/'), lower.replace(/\//g, '\\')]);
  for (const variant of variants) {
    if (variant.length >= 4) {
      out.push({ name: ruleName, needle: variant });
    }
  }
}

/**
 * Builds runtime-specific privacy rules using stable rule names so error reports never leak
 * local paths, environment values, or the operator username.
 *
 * @param {{ workspaceRoot?: string, env?: NodeJS.ProcessEnv, homedir?: string, runtimeUsername?: string }} [ctx]
 */
export function buildRuntimePrivacyRules(ctx = {}) {
  const {
    workspaceRoot = process.cwd(),
    env = process.env,
    homedir = (() => {
      try {
        return os.homedir();
      } catch {
        return '';
      }
    })(),
    runtimeUsername = getRuntimeUsernameNeedle(),
  } = ctx;

  const out = [];
  pushPathRuleVariants(out, 'workspace_root', workspaceRoot);
  pushPathRuleVariants(out, 'user_home', homedir);

  for (const envKey of RUNTIME_ENV_KEYS) {
    pushPathRuleVariants(out, `env_${envKey}`, env?.[envKey]);
  }

  const normUser = typeof runtimeUsername === 'string' ? runtimeUsername.trim().toLowerCase() : '';
  if (normUser.length >= 4 && !GENERIC_CI_USERS_RE.test(normUser)) {
    out.push({ name: 'runtime_username', needle: normUser });
  }
  return out;
}

function buildEffectiveRules(extraNeedles = [], options = {}) {
  const includePublicDistRules = options.includePublicDistRules !== false;
  const rules = PRIVACY_SCAN_RULES.filter((r) => includePublicDistRules || !r.publicOnly);
  const seenStaticNeedles = new Set(
    rules.filter((r) => typeof r.needle === 'string').map((r) => r.needle),
  );
  const seenNamedNeedles = new Set();

  for (const extra of extraNeedles) {
    if (!extra) continue;
    if (typeof extra === 'string') {
      const norm = extra.trim().toLowerCase();
      if (!norm || seenStaticNeedles.has(norm)) continue;
      if ([...seenStaticNeedles].some((existing) => norm.includes(existing))) continue;
      seenStaticNeedles.add(norm);
      rules.push({ name: norm, needle: norm });
    } else if (typeof extra === 'object' && typeof extra.needle === 'string') {
      const norm = extra.needle.trim().toLowerCase();
      const label = String(extra.name || '').trim();
      if (!norm || !label) continue;
      const dedupeKey = `${label}\0${norm}`;
      if (seenNamedNeedles.has(dedupeKey)) continue;
      seenNamedNeedles.add(dedupeKey);
      rules.push({ name: label, needle: norm });
    } else if (typeof extra === 'object' && extra.re instanceof RegExp) {
      const cleanFlags = extra.re.flags.replace(/g/g, '');
      const flags = cleanFlags.includes('i') ? cleanFlags : `${cleanFlags}i`;
      rules.push({
        name: String(extra.name || 'custom_regex'),
        re: new RegExp(extra.re.source, flags),
      });
    }
  }
  return rules;
}

function findInHaystack(hay, rule) {
  if (!hay) return -1;
  return rule.re ? hay.search(rule.re) : hay.indexOf(rule.needle);
}

/**
 * Scans a binary buffer across:
 *   1. ASCII / Latin-1
 *   2. UTF-8 (for non-ASCII needles)
 *   3. UTF-16LE even byte alignment (offset 0)
 *   4. UTF-16LE odd byte alignment (offset 1, truncated to even byte length)
 *
 * @param {Buffer | Uint8Array} buf
 * @param {Array<string | { name: string, needle: string } | { name?: string, re: RegExp }>} [extraNeedles]
 * @param {{ includePublicDistRules?: boolean }} [options]
 */
export function scanBufferPrivacy(buf, extraNeedles = [], options = {}) {
  if (!Buffer.isBuffer(buf) && !(buf instanceof Uint8Array)) {
    throw new TypeError('scanBufferPrivacy expects a Buffer or Uint8Array');
  }
  const rawBuf = Buffer.isBuffer(buf)
    ? buf
    : Buffer.from(buf.buffer, buf.byteOffset, buf.byteLength);

  const ascii = rawBuf.toString('latin1').toLowerCase();
  const rules = buildEffectiveRules(extraNeedles, options);
  const needsUtf8 = rules.some((r) => typeof r.needle === 'string' && NON_ASCII_RE.test(r.needle));
  const utf8 = needsUtf8 ? rawBuf.toString('utf8').toLowerCase() : '';

  const evenByteLen = rawBuf.length & ~1;
  const utf16Even = evenByteLen > 0
    ? rawBuf.subarray(0, evenByteLen).toString('utf16le').toLowerCase()
    : '';

  const oddSlice = rawBuf.length > 1 ? rawBuf.subarray(1) : Buffer.alloc(0);
  const oddByteLen = oddSlice.length & ~1;
  const utf16Odd = oddByteLen > 0
    ? oddSlice.subarray(0, oddByteLen).toString('utf16le').toLowerCase()
    : '';

  const leaksByName = new Map();
  const uniqueRuleNames = new Set();

  for (const rule of rules) {
    uniqueRuleNames.add(rule.name);
    const isNonAsciiNeedle = typeof rule.needle === 'string' && NON_ASCII_RE.test(rule.needle);
    const ia = isNonAsciiNeedle ? -1 : findInHaystack(ascii, rule);
    const iu8 = isNonAsciiNeedle ? findInHaystack(utf8, rule) : -1;
    const iuEven = findInHaystack(utf16Even, rule);
    const iuOdd = findInHaystack(utf16Odd, rule);

    if (ia >= 0 || iu8 >= 0 || iuEven >= 0 || iuOdd >= 0) {
      let entry = leaksByName.get(rule.name);
      if (!entry) {
        entry = {
          needle: rule.name,
          encodings: [],
          asciiOffset: -1,
          utf8Offset: -1,
          utf16EvenOffset: -1,
          utf16OddOffset: -1,
        };
        leaksByName.set(rule.name, entry);
      }
      const addEnc = (enc) => {
        if (!entry.encodings.includes(enc)) entry.encodings.push(enc);
      };
      if (ia >= 0) {
        addEnc('ascii');
        if (entry.asciiOffset < 0 || ia < entry.asciiOffset) entry.asciiOffset = ia;
      }
      if (iu8 >= 0) {
        addEnc('utf8');
        if (entry.utf8Offset < 0 || iu8 < entry.utf8Offset) entry.utf8Offset = iu8;
      }
      if (iuEven >= 0) {
        addEnc('utf16le-even');
        const off = iuEven * 2;
        if (entry.utf16EvenOffset < 0 || off < entry.utf16EvenOffset) entry.utf16EvenOffset = off;
      }
      if (iuOdd >= 0) {
        addEnc('utf16le-odd');
        const off = 1 + iuOdd * 2;
        if (entry.utf16OddOffset < 0 || off < entry.utf16OddOffset) entry.utf16OddOffset = off;
      }
    }
  }

  const leaks = [...leaksByName.values()];
  return {
    ok: leaks.length === 0,
    leaks,
    matchedNeedles: leaks.map((l) => l.needle),
    ruleCount: uniqueRuleNames.size,
  };
}

/**
 * Converts caller-supplied synthetic canary tokens into privacy rules with stable
 * non-sensitive labels so reports never echo raw canary values.
 *
 * @param {Array<string | { name?: string, token: string }>} [canaries]
 */
export function buildCanaryPrivacyRules(canaries = []) {
  if (!Array.isArray(canaries)) {
    throw new TypeError('buildCanaryPrivacyRules expects an array of canary strings or { name, token } objects');
  }
  const out = [];
  for (let idx = 0; idx < canaries.length; idx += 1) {
    const item = canaries[idx];
    const isObj = item && typeof item === 'object';
    const rawToken = typeof item === 'string' ? item : isObj ? item.token : '';
    const trimmed = typeof rawToken === 'string' ? rawToken.trim() : '';
    if (trimmed.length < 4) {
      throw new Error(`Invalid synthetic canary token at index ${idx}: must be a non-empty string with length >= 4`);
    }
    const rawLabel = isObj && typeof item.name === 'string' && item.name.trim()
      ? item.name.trim()
      : `synthetic_canary_${idx + 1}`;
    const safeLabel = rawLabel.toLowerCase().includes(trimmed.toLowerCase())
      ? `synthetic_canary_${idx + 1}`
      : rawLabel;
    out.push({ name: safeLabel, needle: trimmed.toLowerCase() });
  }
  return out;
}

/**
 * Scans a binary or UTF-8/UTF-16LE text artifact (file path or Buffer/Uint8Array)
 * strictly for injected synthetic canary tokens across ASCII, UTF-8, and UTF-16LE even/odd alignments.
 *
 * @param {string | Buffer | Uint8Array} target
 * @param {Array<string | { name?: string, token: string }>} canaries
 */
export function scanArtifactForCanaries(target, canaries = []) {
  const canaryRules = buildCanaryPrivacyRules(canaries);
  if (canaryRules.length === 0) {
    throw new Error('scanArtifactForCanaries requires at least one synthetic canary token');
  }
  let buf;
  if (Buffer.isBuffer(target) || target instanceof Uint8Array) {
    buf = Buffer.isBuffer(target) ? target : Buffer.from(target.buffer, target.byteOffset, target.byteLength);
  } else if (typeof target === 'string' && target.trim()) {
    const resolved = path.resolve(target);
    if (!fs.existsSync(resolved) || !fs.statSync(resolved).isFile()) {
      throw new Error(`CANARY_SCAN_ERR: artifact file not found (${path.basename(resolved)})`);
    }
    buf = fs.readFileSync(resolved);
  } else {
    throw new TypeError('scanArtifactForCanaries expects a file path, Buffer, or Uint8Array');
  }

  const rawBuf = buf;
  const ascii = rawBuf.toString('latin1').toLowerCase();
  const needsUtf8 = canaryRules.some((r) => NON_ASCII_RE.test(r.needle));
  const utf8 = needsUtf8 ? rawBuf.toString('utf8').toLowerCase() : '';
  const evenByteLen = rawBuf.length & ~1;
  const utf16Even = evenByteLen > 0 ? rawBuf.subarray(0, evenByteLen).toString('utf16le').toLowerCase() : '';
  const oddSlice = rawBuf.length > 1 ? rawBuf.subarray(1) : Buffer.alloc(0);
  const oddByteLen = oddSlice.length & ~1;
  const utf16Odd = oddByteLen > 0 ? oddSlice.subarray(0, oddByteLen).toString('utf16le').toLowerCase() : '';

  const leaks = [];
  for (const rule of canaryRules) {
    const isNonAscii = NON_ASCII_RE.test(rule.needle);
    const ia = isNonAscii ? -1 : findInHaystack(ascii, rule);
    const iu8 = isNonAscii ? findInHaystack(utf8, rule) : -1;
    const iuEven = findInHaystack(utf16Even, rule);
    const iuOdd = findInHaystack(utf16Odd, rule);
    if (ia >= 0 || iu8 >= 0 || iuEven >= 0 || iuOdd >= 0) {
      const encodings = [];
      if (ia >= 0) encodings.push('ascii');
      if (iu8 >= 0) encodings.push('utf8');
      if (iuEven >= 0) encodings.push('utf16le-even');
      if (iuOdd >= 0) encodings.push('utf16le-odd');
      leaks.push({
        needle: rule.name,
        encodings,
        asciiOffset: ia,
        utf8Offset: iu8,
        utf16EvenOffset: iuEven >= 0 ? iuEven * 2 : -1,
        utf16OddOffset: iuOdd >= 0 ? 1 + iuOdd * 2 : -1,
      });
    }
  }

  return {
    ok: leaks.length === 0,
    leaks,
    matchedNeedles: leaks.map((l) => l.needle),
    ruleCount: canaryRules.length,
  };
}

/**
 * Reads `binPath` from disk, merges static SSOT rules with dynamic runtime rules
 * (`workspace_root`, `user_home`, `env_CARGO_HOME`, `env_RUSTUP_HOME`, `env_CARGO_TARGET_DIR`,
 * `runtime_username`), runs `scanBufferPrivacy`, and throws using only stable rule names
 * (never printing matched sensitive values or local paths).
 *
 * @param {string} binPath
 * @param {Array<string | { name: string, needle: string } | { name?: string, re: RegExp }>} [extraNeedles]
 * @param {{ includePublicDistRules?: boolean, workspaceRoot?: string, env?: NodeJS.ProcessEnv, homedir?: string, runtimeUsername?: string, canaries?: Array<string | { name?: string, token: string }> }} [options]
 */
export function deepBinaryPrivacyScan(binPath, extraNeedles = [], options = {}) {
  assert.ok(binPath && typeof binPath === 'string', 'deepBinaryPrivacyScan requires a non-empty binPath');
  const resolved = path.resolve(binPath);
  const displayName = path.basename(resolved);
  if (!fs.existsSync(resolved)) {
    throw new Error(`DEEP_BINARY_PRIVACY_SCAN_ERR: binary not found (${displayName})`);
  }
  const stat = fs.statSync(resolved);
  if (!stat.isFile()) {
    throw new Error(`DEEP_BINARY_PRIVACY_SCAN_ERR: target is not a regular file (${displayName})`);
  }

  const buf = fs.readFileSync(resolved);
  const runtimeRules = buildRuntimePrivacyRules({
    workspaceRoot: options.workspaceRoot,
    env: options.env,
    homedir: options.homedir,
    runtimeUsername: options.runtimeUsername,
  });
  const canaryRules = options.canaries && options.canaries.length > 0
    ? buildCanaryPrivacyRules(options.canaries)
    : [];
  const mergedExtras = [...runtimeRules, ...canaryRules, ...extraNeedles];
  const result = scanBufferPrivacy(buf, mergedExtras, {
    includePublicDistRules: options.includePublicDistRules,
  });

  if (!result.ok) {
    const names = result.matchedNeedles.join(', ');
    throw new Error(
      `DEEP_BINARY_PRIVACY_LEAK in ${displayName}: matched [${names}] — details=${JSON.stringify(result.leaks)}`,
    );
  }

  console.log(
    `DEEP_BINARY_PRIVACY_SCAN_OK (${displayName}, ${buf.length} bytes, 0 leaks across ${result.ruleCount} rules)`,
  );
  return result;
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  const args = process.argv.slice(2);
  const targets = [];
  const canaries = [];
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === '--canary') {
      if (i + 1 >= args.length) {
        console.error('Usage: --canary <synthetic-token>');
        process.exit(2);
      }
      canaries.push(args[i + 1]);
      i += 1;
    } else if (arg.startsWith('--canary=')) {
      canaries.push(arg.slice('--canary='.length));
    } else if (!arg.startsWith('--')) {
      targets.push(arg);
    }
  }
  if (targets.length === 0) {
    console.error('Usage: node scripts/scan_binary_privacy.mjs [--canary <token>]... <bin-path> [more-bin-paths...]');
    process.exit(2);
  }
  try {
    for (const target of targets) {
      deepBinaryPrivacyScan(target, [], canaries.length > 0 ? { canaries } : {});
    }
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}

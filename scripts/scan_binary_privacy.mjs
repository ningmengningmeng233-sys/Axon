import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const F_AI_BOUNDARY_RE = /f:[\\/]ai(?:[^a-z0-9_]|$)/i;

/**
 * Single Source of Truth (SSOT) binary privacy rules for public / external builds.
 * - `f:/ai` & `f:\ai` use strict boundary regex F_AI_BOUNDARY_RE so `f:/air` is never false-flagged.
 * - `startoken` covers both `startoken` and `startokenc1connect` without redundant duplicate hits.
 */
export const PRIVACY_SCAN_RULES = Object.freeze([
  Object.freeze({ name: 'c:\\users\\', needle: 'c:\\users\\' }),
  Object.freeze({ name: 'c:/users/', needle: 'c:/users/' }),
  Object.freeze({ name: '/users/runner', needle: '/users/runner' }),
  Object.freeze({ name: '/home/runner', needle: '/home/runner' }),
  Object.freeze({ name: 'f:/ai', re: F_AI_BOUNDARY_RE }),
  Object.freeze({ name: 'target-lingoball', needle: 'target-lingoball' }),
  Object.freeze({ name: 'startoken', needle: 'startoken' }),
  Object.freeze({ name: 'hark-gateway', needle: 'hark-gateway' }),
  Object.freeze({ name: 'cmdc-pak', needle: 'cmdc-pak' }),
  Object.freeze({ name: 'cmdc-pool', needle: 'cmdc-pool' }),
  Object.freeze({ name: 'magpie-codex', needle: 'magpie-codex' }),
  Object.freeze({ name: 'magpie-windows-amd64', needle: 'magpie-windows-amd64' }),
  Object.freeze({ name: 'haoran168', needle: 'haoran168' }),
  Object.freeze({ name: 'dafeiyu', needle: 'dafeiyu' }),
  Object.freeze({ name: 'ningmeng', needle: 'ningmeng' }),
  Object.freeze({ name: 'e2e-test-hooks', needle: 'e2e-test-hooks' }),
]);

const GENERIC_CI_USERS_RE = /^(root|user|admin|runner|runneradmin|defaultaccount|guest)$/i;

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

function buildEffectiveRules(extraNeedles = []) {
  const rules = [...PRIVACY_SCAN_RULES];
  const seenNeedles = new Set(
    PRIVACY_SCAN_RULES.filter((r) => typeof r.needle === 'string').map((r) => r.needle),
  );

  for (const extra of extraNeedles) {
    if (!extra) continue;
    if (typeof extra === 'string') {
      const norm = extra.trim().toLowerCase();
      if (!norm || seenNeedles.has(norm)) continue;
      if ([...seenNeedles].some((existing) => norm.includes(existing))) continue;
      seenNeedles.add(norm);
      rules.push({ name: norm, needle: norm });
    } else if (typeof extra === 'object' && extra.re instanceof RegExp) {
      const cleanFlags = extra.re.flags.replace(/g/g, '');
      const flags = cleanFlags.includes('i') ? cleanFlags : `${cleanFlags}i`;
      rules.push({
        name: String(extra.name || extra.re),
        re: new RegExp(extra.re.source, flags),
      });
    }
  }
  return rules;
}

/**
 * Scans a binary buffer across:
 *   1. ASCII / Latin-1
 *   2. UTF-16LE even byte alignment (offset 0)
 *   3. UTF-16LE odd byte alignment (offset 1, truncated to even byte length)
 *
 * @param {Buffer | Uint8Array} buf
 * @param {Array<string | { name?: string, re: RegExp }>} [extraNeedles]
 */
export function scanBufferPrivacy(buf, extraNeedles = []) {
  if (!Buffer.isBuffer(buf) && !(buf instanceof Uint8Array)) {
    throw new TypeError('scanBufferPrivacy expects a Buffer or Uint8Array');
  }
  const rawBuf = Buffer.isBuffer(buf)
    ? buf
    : Buffer.from(buf.buffer, buf.byteOffset, buf.byteLength);

  const ascii = rawBuf.toString('latin1').toLowerCase();

  const evenByteLen = rawBuf.length & ~1;
  const utf16Even = evenByteLen > 0
    ? rawBuf.subarray(0, evenByteLen).toString('utf16le').toLowerCase()
    : '';

  const oddSlice = rawBuf.length > 1 ? rawBuf.subarray(1) : Buffer.alloc(0);
  const oddByteLen = oddSlice.length & ~1;
  const utf16Odd = oddByteLen > 0
    ? oddSlice.subarray(0, oddByteLen).toString('utf16le').toLowerCase()
    : '';

  const rules = buildEffectiveRules(extraNeedles);
  const leaks = [];

  for (const rule of rules) {
    const ia = rule.re ? ascii.search(rule.re) : ascii.indexOf(rule.needle);
    const iuEven = utf16Even
      ? (rule.re ? utf16Even.search(rule.re) : utf16Even.indexOf(rule.needle))
      : -1;
    const iuOdd = utf16Odd
      ? (rule.re ? utf16Odd.search(rule.re) : utf16Odd.indexOf(rule.needle))
      : -1;

    if (ia >= 0 || iuEven >= 0 || iuOdd >= 0) {
      const encodings = [];
      if (ia >= 0) encodings.push('ascii');
      if (iuEven >= 0) encodings.push('utf16le-even');
      if (iuOdd >= 0) encodings.push('utf16le-odd');
      leaks.push({
        needle: rule.name,
        encodings,
        asciiOffset: ia,
        utf16EvenOffset: iuEven >= 0 ? iuEven * 2 : -1,
        utf16OddOffset: iuOdd >= 0 ? 1 + iuOdd * 2 : -1,
      });
    }
  }

  return {
    ok: leaks.length === 0,
    leaks,
    matchedNeedles: leaks.map((l) => l.needle),
    ruleCount: rules.length,
  };
}

/**
 * Reads `binPath` from disk, includes the active non-generic OS username needle,
 * runs `scanBufferPrivacy`, throws a descriptive error listing matched needle names on leak,
 * and logs `DEEP_BINARY_PRIVACY_SCAN_OK` on clean pass.
 *
 * @param {string} binPath
 * @param {Array<string | { name?: string, re: RegExp }>} [extraNeedles]
 */
export function deepBinaryPrivacyScan(binPath, extraNeedles = []) {
  assert.ok(binPath && typeof binPath === 'string', 'deepBinaryPrivacyScan requires a non-empty binPath');
  const resolved = path.resolve(binPath);
  if (!fs.existsSync(resolved)) {
    throw new Error(`DEEP_BINARY_PRIVACY_SCAN_ERR: binary not found at ${resolved}`);
  }
  const stat = fs.statSync(resolved);
  if (!stat.isFile()) {
    throw new Error(`DEEP_BINARY_PRIVACY_SCAN_ERR: path is not a regular file: ${resolved}`);
  }

  const buf = fs.readFileSync(resolved);
  const runtimeUser = getRuntimeUsernameNeedle();
  const mergedExtras = runtimeUser ? [runtimeUser, ...extraNeedles] : [...extraNeedles];
  const result = scanBufferPrivacy(buf, mergedExtras);

  if (!result.ok) {
    const names = result.matchedNeedles.join(', ');
    throw new Error(
      `DEEP_BINARY_PRIVACY_LEAK in ${resolved}: matched [${names}] — details=${JSON.stringify(result.leaks)}`,
    );
  }

  console.log(
    `DEEP_BINARY_PRIVACY_SCAN_OK (${resolved}, ${buf.length} bytes, 0 leaks across ${result.ruleCount} rules)`,
  );
  return result;
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  const targets = process.argv.slice(2).filter((arg) => !arg.startsWith('--'));
  if (targets.length === 0) {
    console.error('Usage: node scripts/scan_binary_privacy.mjs <bin-path> [more-bin-paths...]');
    process.exit(2);
  }
  try {
    for (const target of targets) {
      deepBinaryPrivacyScan(target);
    }
  } catch (err) {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  }
}

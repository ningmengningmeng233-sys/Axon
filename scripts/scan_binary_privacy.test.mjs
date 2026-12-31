import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  PRIVACY_SCAN_RULES,
  buildCanaryPrivacyRules,
  buildRuntimePrivacyRules,
  deepBinaryPrivacyScan,
  scanArtifactForCanaries,
  scanBufferPrivacy,
} from './scan_binary_privacy.mjs';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const scannerCliPath = path.join(__dirname, 'scan_binary_privacy.mjs');

function makeAsciiBuf(text) {
  return Buffer.concat([
    Buffer.from([0x7f, 0x45, 0x4c, 0x46, 0x00]),
    Buffer.from(text, 'latin1'),
    Buffer.from([0x00, 0xff]),
  ]);
}

function makeUtf16EvenBuf(text, trailingOddByte = false) {
  // Prefix length = 4 bytes (even offset)
  const parts = [
    Buffer.from([0x4d, 0x5a, 0x90, 0x00]),
    Buffer.from(text, 'utf16le'),
    Buffer.from([0x00, 0x00]),
  ];
  if (trailingOddByte) {
    parts.push(Buffer.from([0xfe]));
  }
  return Buffer.concat(parts);
}

function makeUtf16OddBuf(text, trailingEvenTotal = false) {
  // Prefix length = 3 bytes (odd offset 3)
  const parts = [
    Buffer.from([0x4d, 0x5a, 0x90]),
    Buffer.from(text, 'utf16le'),
    Buffer.from([0x00, 0x00]),
  ];
  if (trailingEvenTotal) {
    parts.push(Buffer.from([0xaa]));
  }
  return Buffer.concat(parts);
}

test('PRIVACY_SCAN_RULES deduplicates startoken vs startokenc1connect and includes non-ASCII public markers', () => {
  const names = PRIVACY_SCAN_RULES.map((r) => r.name);
  assert.ok(names.includes('startoken'));
  assert.ok(!names.includes('startokenc1connect'));
  assert.ok(names.includes('hark账号指挥台'));
  assert.ok(names.includes('e2e-test-hooks'));
});

test('scanBufferPrivacy table-driven matrix across ASCII, UTF-16LE even/odd offsets, and f:/ai boundary', async (t) => {
  const cases = [
    {
      name: 'clean binary buffer has 0 hits',
      buf: makeAsciiBuf('Axon v2.4.0 https://github.com/ningmengningmeng233-sys/Axon/releases/latest /s/src-tauri/src/main.rs'),
      expectOk: true,
      expectNeedles: [],
    },
    {
      name: 'personal ningmeng email still blocked across ASCII and UTF-16LE',
      buf: makeUtf16OddBuf('contact=ningmeng233@example.com'),
      expectOk: false,
      expectNeedles: ['ningmeng_email'],
      expectEncoding: 'utf16le-odd',
    },
    {
      name: 'empty and 1-byte buffers have 0 hits without out-of-bounds error',
      buf: Buffer.from([0x00]),
      expectOk: true,
      expectNeedles: [],
    },
    {
      name: 'f:/air false-positive guard (ASCII + UTF-16LE even + UTF-16LE odd) produces 0 hits',
      buf: Buffer.concat([
        makeAsciiBuf('shader_ref:/air/flow f:/airdrop F:\\airplane f:/ai_helper f:/ai2'),
        makeUtf16EvenBuf('f:/air/module'),
        makeUtf16OddBuf('F:\\air\\ textures'),
      ]),
      expectOk: true,
      expectNeedles: [],
    },
    {
      name: 'ASCII hit on hark-gateway',
      buf: makeAsciiBuf('https://internal.example/hark-gateway/v1'),
      expectOk: false,
      expectNeedles: ['hark-gateway'],
      expectEncoding: 'ascii',
    },
    {
      name: 'ASCII hit on StarTokenC1Connect resolves to single deduplicated startoken needle',
      buf: makeAsciiBuf('provider=StarTokenC1Connect'),
      expectOk: false,
      expectNeedles: ['startoken'],
      expectEncoding: 'ascii',
    },
    {
      name: 'ASCII hit on f:/ai/repo',
      buf: makeAsciiBuf('remap_miss=f:/ai/repo/lingo/src/lib.rs'),
      expectOk: false,
      expectNeedles: ['f:/ai'],
      expectEncoding: 'ascii',
    },
    {
      name: 'ASCII hit on F:\\ai\\x (uppercase + backslashes)',
      buf: makeAsciiBuf('panic at F:\\ai\\x\\main.rs:42:5'),
      expectOk: false,
      expectNeedles: ['f:/ai'],
      expectEncoding: 'ascii',
    },
    {
      name: 'UTF-16LE even-offset (offset 0/4) hit on cmdc-pool with odd total buffer length',
      buf: makeUtf16EvenBuf('auth_provider=cmdc-pool', true),
      expectOk: false,
      expectNeedles: ['cmdc-pool'],
      expectEncoding: 'utf16le-even',
    },
    {
      name: 'UTF-16LE odd-offset (offset 1/3) hit on hark-gateway (missed by naive buf.toString("utf16le"))',
      buf: makeUtf16OddBuf('wide_str=hark-gateway', true),
      expectOk: false,
      expectNeedles: ['hark-gateway'],
      expectEncoding: 'utf16le-odd',
    },
    {
      name: 'UTF-16LE odd-offset hit on F:\\ai\\x',
      buf: makeUtf16OddBuf('wide_path=F:\\ai\\x\\secret.rs', false),
      expectOk: false,
      expectNeedles: ['f:/ai'],
      expectEncoding: 'utf16le-odd',
    },
    {
      name: 'UTF-16LE even-offset hit on e2e-test-hooks',
      buf: makeUtf16EvenBuf('feature="e2e-test-hooks"'),
      expectOk: false,
      expectNeedles: ['e2e-test-hooks'],
      expectEncoding: 'utf16le-even',
    },
    {
      name: 'custom extraNeedles hit on UTF-16LE odd offset and deduplicate against startoken',
      buf: makeUtf16OddBuf('user_path=customleakuser99'),
      extraNeedles: ['CustomLeakUser99', 'startokenc1connect'],
      expectOk: false,
      expectNeedles: ['customleakuser99'],
      expectEncoding: 'utf16le-odd',
    },
    {
      name: 'non-ASCII UTF-8 hit on Hark账号指挥台 (mixed case)',
      buf: Buffer.concat([Buffer.from([0x7f, 0x45, 0x4c, 0x46, 0x00]), Buffer.from('label=HARK账号指挥台', 'utf8'), Buffer.from([0x00])]),
      expectOk: false,
      expectNeedles: ['hark账号指挥台'],
      expectEncoding: 'utf8',
    },
    {
      name: 'non-ASCII UTF-16LE odd-offset hit on Hark账号指挥台',
      buf: makeUtf16OddBuf('title=Hark账号指挥台', true),
      expectOk: false,
      expectNeedles: ['hark账号指挥台'],
      expectEncoding: 'utf16le-odd',
    },
    {
      name: 'non-ASCII UTF-16LE even-offset hit on Hark账号指挥台',
      buf: makeUtf16EvenBuf('title=hark账号指挥台'),
      expectOk: false,
      expectNeedles: ['hark账号指挥台'],
      expectEncoding: 'utf16le-even',
    },
  ];

  for (const tc of cases) {
    await t.test(tc.name, () => {
      const res = scanBufferPrivacy(tc.buf, tc.extraNeedles || []);
      assert.equal(
        res.ok,
        tc.expectOk,
        `expected ok=${tc.expectOk}, got leaks=${JSON.stringify(res.leaks)}`,
      );
      assert.deepEqual(res.matchedNeedles, tc.expectNeedles);
      if (tc.expectEncoding) {
        assert.equal(res.leaks.length, 1);
        assert.ok(
          res.leaks[0].encodings.includes(tc.expectEncoding),
          `expected encoding ${tc.expectEncoding} in ${JSON.stringify(res.leaks[0])}`,
        );
        if (tc.expectEncoding === 'utf16le-odd') {
          assert.equal(res.leaks[0].asciiOffset, -1);
          assert.equal(res.leaks[0].utf16EvenOffset, -1);
          assert.ok(res.leaks[0].utf16OddOffset >= 1 && res.leaks[0].utf16OddOffset % 2 === 1);
        }
      }
    });
  }
});

test('deepBinaryPrivacyScan and CLI print matched needle names on leak and pass on clean binary', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'axon-bin-privacy-'));
  try {
    const cleanBin = path.join(tmpDir, 'clean.bin');
    fs.writeFileSync(cleanBin, Buffer.concat([
      makeAsciiBuf('clean release binary f:/air/ok'),
      makeUtf16OddBuf('f:/airdrop/ok'),
    ]));

    const cleanRes = deepBinaryPrivacyScan(cleanBin);
    assert.equal(cleanRes.ok, true);

    const cliClean = spawnSync(process.execPath, [scannerCliPath, cleanBin], {
      encoding: 'utf8',
    });
    assert.equal(cliClean.status, 0, `expected CLI exit 0, stderr=${cliClean.stderr}`);
    assert.match(cliClean.stdout, /DEEP_BINARY_PRIVACY_SCAN_OK/);

    const leakyBin = path.join(tmpDir, 'leaky.bin');
    fs.writeFileSync(leakyBin, Buffer.concat([
      makeAsciiBuf('endpoint=hark-gateway'),
      makeUtf16OddBuf('src=F:\\ai\\x\\mod.rs'),
    ]));

    assert.throws(
      () => deepBinaryPrivacyScan(leakyBin),
      (err) => {
        assert.match(err.message, /DEEP_BINARY_PRIVACY_LEAK/);
        assert.match(err.message, /f:\/ai/);
        assert.match(err.message, /hark-gateway/);
        return true;
      },
    );

    const cliLeaky = spawnSync(process.execPath, [scannerCliPath, leakyBin], {
      encoding: 'utf8',
    });
    assert.equal(cliLeaky.status, 1, 'expected CLI exit 1 on privacy leak');
    assert.match(cliLeaky.stderr, /DEEP_BINARY_PRIVACY_LEAK/);
    assert.match(cliLeaky.stderr, /matched \[f:\/ai, hark-gateway\]/);
    assert.equal(cliLeaky.stderr.includes(tmpDir), false, 'CLI error must not print full local temp path');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('runtime privacy rules cover workspace, home, cargo/rustup/target env, and username without leaking raw values', () => {
  const secretWs = 'D:\\SecretProjAlpha\\repo';
  const secretHome = 'C:\\Users\\PrivateOperator\\home';
  const secretCargo = 'D:\\CustomCargoHome';
  const secretRustup = 'D:\\CustomRustupHome';
  const secretTarget = 'D:\\CustomTargetDir';
  const secretUser = 'PrivateOperator';

  const rules = buildRuntimePrivacyRules({
    workspaceRoot: secretWs,
    homedir: secretHome,
    env: {
      CARGO_HOME: secretCargo,
      RUSTUP_HOME: secretRustup,
      CARGO_TARGET_DIR: secretTarget,
    },
    runtimeUsername: secretUser,
  });

  // 确认规则名稳定且不包含任何原始路径或用户名
  for (const r of rules) {
    assert.equal(r.name.includes(secretUser), false);
    assert.equal(r.name.includes('SecretProjAlpha'), false);
    assert.equal(r.name.includes('CustomCargoHome'), false);
  }

  // 非 ASCII 工作区 + 大小写/正反斜杠变体 + UTF-16LE 奇偶位全部命中且不泄原值
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'axon-bin-runtime-'));
  try {
    const binPath = path.join(tmpDir, 'runtime-leak.bin');
    fs.writeFileSync(
      binPath,
      Buffer.concat([
        makeAsciiBuf('ws=d:/secretprojalpha/repo cargo=D:\\CUSTOMCARGOHOME'),
        makeUtf16OddBuf('rustup=d:/customrustuphome target=d:/customtargetdir'),
        makeUtf16EvenBuf(`home=d:/other/${secretUser.toLowerCase()}`),
      ]),
    );

    assert.throws(
      () =>
        deepBinaryPrivacyScan(binPath, [], {
          workspaceRoot: secretWs,
          homedir: secretHome,
          env: {
            CARGO_HOME: secretCargo,
            RUSTUP_HOME: secretRustup,
            CARGO_TARGET_DIR: secretTarget,
          },
          runtimeUsername: secretUser,
        }),
      (err) => {
        for (const expectedName of [
          'workspace_root',
          'env_CARGO_HOME',
          'env_RUSTUP_HOME',
          'env_CARGO_TARGET_DIR',
          'runtime_username',
        ]) {
          assert.ok(err.message.includes(expectedName), `expected rule name ${expectedName} in ${err.message}`);
        }
        for (const rawSecret of ['secretprojalpha', 'customcargohome', 'customrustuphome', 'customtargetdir', 'privateoperator']) {
          assert.equal(err.message.toLowerCase().includes(rawSecret), false, `error must not leak raw value ${rawSecret}`);
        }
        assert.equal(err.message.includes(tmpDir), false, 'error must not leak local directory path');
        return true;
      },
    );

    // 个人版 includePublicDistRules=false 时仍拦 e2e-test-hooks 与动态路径，但放行公开版专属词
    const internalBuf = makeAsciiBuf('gateway=hark-gateway brand=Hark账号指挥台');
    const internalRes = scanBufferPrivacy(internalBuf, [], { includePublicDistRules: false });
    assert.equal(internalRes.ok, true);

    const hookRes = scanBufferPrivacy(makeAsciiBuf('flag=e2e-test-hooks'), [], { includePublicDistRules: false });
    assert.equal(hookRes.ok, false);
    assert.deepEqual(hookRes.matchedNeedles, ['e2e-test-hooks']);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('baseline 23 privacy rules remain intact and synthetic canary detector catches ASCII/UTF-8/UTF-16LE leaks without echoing token', () => {
  assert.equal(PRIVACY_SCAN_RULES.length, 17, 'expected 17 static privacy rules');
  const runtimeRules = buildRuntimePrivacyRules({
    workspaceRoot: 'D:\\SampleWs\\Axon',
    homedir: 'C:\\Users\\SampleOperator',
    env: {
      CARGO_HOME: 'D:\\SampleCargo',
      RUSTUP_HOME: 'D:\\SampleRustup',
      CARGO_TARGET_DIR: 'D:\\SampleTarget',
    },
    runtimeUsername: 'SampleOperator',
  });
  const runtimeNames = new Set(runtimeRules.map((r) => r.name));
  assert.equal(runtimeNames.size, 6, 'expected 6 unique runtime privacy rules (17 + 6 = 23 total)');

  assert.throws(() => buildCanaryPrivacyRules(['']), /Invalid synthetic canary/);
  assert.throws(() => buildCanaryPrivacyRules(['ab']), /Invalid synthetic canary/);

  const canaryAscii = 'SYNTHETIC_CANARY_ALPHA_9f8e7d6c';
  const canaryUtf8 = '合成金丝雀标记_AXON_CANARY';
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'axon-canary-'));
  try {
    const cleanText = path.join(tmpDir, 'clean.txt');
    fs.writeFileSync(cleanText, 'ordinary release text without markers\n', 'utf8');
    assert.equal(scanArtifactForCanaries(cleanText, [canaryAscii, canaryUtf8]).ok, true);

    const leakedText = path.join(tmpDir, 'leaked.txt');
    fs.writeFileSync(leakedText, `header\nline=${canaryUtf8}\nfooter\n`, 'utf8');
    const textHit = scanArtifactForCanaries(leakedText, [
      { name: 'canary_ascii', token: canaryAscii },
      { name: 'canary_utf8', token: canaryUtf8 },
    ]);
    assert.equal(textHit.ok, false);
    assert.deepEqual(textHit.matchedNeedles, ['canary_utf8']);
    assert.ok(textHit.leaks[0].encodings.includes('utf8'));

    const leakedBinOdd = path.join(tmpDir, 'leaked-odd.bin');
    fs.writeFileSync(leakedBinOdd, makeUtf16OddBuf(`blob=${canaryAscii}`));
    assert.throws(
      () => deepBinaryPrivacyScan(leakedBinOdd, [], { canaries: [canaryAscii] }),
      (err) => {
        assert.match(err.message, /synthetic_canary_1/);
        assert.equal(err.message.toLowerCase().includes(canaryAscii.toLowerCase()), false, 'must not echo canary token');
        return true;
      },
    );

    // If caller accidentally sets label containing the raw token, sanitize it to synthetic_canary_N
    const sanitizedRules = buildCanaryPrivacyRules([{ name: `leak-${canaryAscii}`, token: canaryAscii }]);
    assert.equal(sanitizedRules[0].name, 'synthetic_canary_1');

    // CLI --canary support
    const cliHit = spawnSync(process.execPath, [scannerCliPath, '--canary', canaryAscii, leakedBinOdd], {
      encoding: 'utf8',
    });
    assert.equal(cliHit.status, 1);
    assert.match(cliHit.stderr, /synthetic_canary_1/);
    assert.equal(cliHit.stderr.toLowerCase().includes(canaryAscii.toLowerCase()), false);
    assert.equal(cliHit.stderr.includes(tmpDir), false);

    const cliClean = spawnSync(process.execPath, [scannerCliPath, `--canary=${canaryAscii}`, cleanText], {
      encoding: 'utf8',
    });
    assert.equal(cliClean.status, 0, cliClean.stderr);
    assert.match(cliClean.stdout, /DEEP_BINARY_PRIVACY_SCAN_OK/);
    assert.match(cliClean.stdout, /24 rules|23 rules|22 rules|21 rules/);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

import {
  MAX_INPUT_UTF8_BYTES,
  RESERVED_WORDS,
  handleRawFrame,
  validateWorkspaceAlias,
} from './mock_stdio.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const MANIFEST_PATH = path.join(__dirname, 'manifest.json');
const MOCK_STDIO_PATH = path.join(__dirname, 'mock_stdio.mjs');
const MANIFEST = JSON.parse(fs.readFileSync(MANIFEST_PATH, 'utf8'));

/**
 * 隔离单次 stdio 请求执行器（强制单超时上限，绝不自动重试）。
 */
async function callMockStdioOnce(rawFrameText, { timeoutMs = 2000 } = {}) {
  return await new Promise((resolve) => {
    const child = spawn(process.execPath, [MOCK_STDIO_PATH], {
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
      // 传入极简无凭证环境，防止任何环境变量泄漏
      env: { PATH: process.env.PATH ?? '' },
    });

    let stdout = '';
    let stderr = '';
    let settled = false;

    const finish = (outcome) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(outcome);
    };

    const timer = setTimeout(() => {
      try {
        child.kill('SIGKILL');
      } catch {
        // ignore if already exited
      }
      finish({
        ok: false,
        timedOut: true,
        error: { code: 'STDIO_TIMEOUT', timeoutMs },
        stdout,
        stderr,
      });
    }, timeoutMs);

    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
      const nl = stdout.indexOf('\n');
      if (nl !== -1) {
        const firstLine = stdout.slice(0, nl);
        try {
          child.stdin.end();
        } catch {
          // ignore
        }
        try {
          const parsed = JSON.parse(firstLine);
          finish({ ok: true, timedOut: false, response: parsed, stderr });
        } catch {
          finish({
            ok: false,
            timedOut: false,
            error: { code: 'INVALID_STDOUT_JSON', raw: firstLine },
            stderr,
          });
        }
      }
    });

    child.stderr.setEncoding('utf8');
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
    });

    child.on('error', (err) => {
      finish({ ok: false, timedOut: false, error: { code: 'SPAWN_ERROR', message: err.message } });
    });

    child.on('exit', (code, signal) => {
      if (!settled) {
        finish({
          ok: false,
          timedOut: false,
          exitCode: code,
          signal,
          error: { code: 'EOF_WITHOUT_REPLY', stdout, stderr },
        });
      }
    });

    child.stdin.write(rawFrameText);
    if (!rawFrameText.endsWith('\n')) {
      child.stdin.write('\n');
    }
    child.stdin.end();
  });
}

// ---------------- 28 个 P2-02 契约测试 ----------------

test('01. manifest.json 仅声明 1 个只读布尔查询工具且全部隔离保证为 false', () => {
  assert.equal(MANIFEST.experimental, true);
  assert.equal(MANIFEST.production_shipped, false);
  assert.equal(MANIFEST.transport, 'stdio-ndjson');
  assert.equal(MANIFEST.tools.length, 1);

  const tool = MANIFEST.tools[0];
  assert.equal(tool.name, 'query_mock_recovery_point');
  assert.equal(tool.readOnlyHint, true);
  assert.equal(tool.mutates, false);
  assert.deepEqual(tool.outputSchema.properties.has_recovery_point, { type: 'boolean' });
  assert.equal(MANIFEST.input_constraints.max_utf8_bytes, 4000);

  for (const [k, v] of Object.entries(MANIFEST.isolation_guarantees)) {
    assert.strictEqual(v, false, `隔离保证 ${k} 必须为 false`);
  }
});

test('02. mock_stdio.mjs 静态安全审计：零 FS/网络/端口/子进程/主力账号/个人路径', () => {
  const src = fs.readFileSync(MOCK_STDIO_PATH, 'utf8');
  assert.doesNotMatch(src, /node:(?:fs|net|http|https|http2|dgram|tls|child_process|os)/);
  assert.doesNotMatch(src, /\b(?:fetch|WebSocket|createServer|listen|execSync|spawnSync|readFileSync|writeFileSync)\b/);
  assert.doesNotMatch(src, /(?:C:\\Users\\|\/Users\/|%APPDATA%|secrets\.enc|__Secure-1PSID|sk-ant-|AIza)/i);
});

test('03. 真实 stdio 子进程调用 tools/list 仅暴露唯一只读工具', async () => {
  const res = await callMockStdioOnce(JSON.stringify({ id: 1, method: 'tools/list' }));
  assert.equal(res.ok, true);
  assert.equal(res.response.ok, true);
  assert.equal(res.response.result.tools.length, 1);
  assert.equal(res.response.result.tools[0].name, 'query_mock_recovery_point');
  assert.equal(res.response.result.tools[0].readOnlyHint, true);
  assert.equal(res.response.result.tools[0].mutates, false);
});

test('04. 真实 stdio 查询已知虚构工作区 ws-with-point 返回严格布尔 true', async () => {
  const req = JSON.stringify({
    id: 2,
    method: 'query_mock_recovery_point',
    params: { workspace_alias: 'ws-with-point' },
  });
  const res = await callMockStdioOnce(req);
  assert.equal(res.ok, true);
  assert.equal(res.response.ok, true);
  assert.strictEqual(typeof res.response.result.has_recovery_point, 'boolean');
  assert.strictEqual(res.response.result.has_recovery_point, true);
  assert.strictEqual(res.response.result.synthetic, true);
});

test('05. 真实 stdio 查询虚构空工作区 ws-empty 与未知别名均返回严格布尔 false', async () => {
  for (const alias of ['ws-empty', 'ws-unseen-99']) {
    const req = JSON.stringify({
      id: 3,
      method: 'query_mock_recovery_point',
      params: { workspace_alias: alias },
    });
    const res = await callMockStdioOnce(req);
    assert.equal(res.ok, true);
    assert.equal(res.response.ok, true);
    assert.strictEqual(res.response.result.has_recovery_point, false);
  }
});

test('06. ASCII 长度边界 3,999 B 允许通过', () => {
  const s = 'a'.repeat(3999);
  assert.equal(Buffer.byteLength(s, 'utf8'), 3999);
  assert.equal(validateWorkspaceAlias(s).ok, true);
});

test('07. ASCII 长度边界 4,000 B 允许通过', () => {
  const s = 'a'.repeat(4000);
  assert.equal(Buffer.byteLength(s, 'utf8'), 4000);
  const res = validateWorkspaceAlias(s);
  assert.equal(res.ok, true);
  assert.equal(res.actualBytes, 4000);
});

test('08. ASCII 长度边界 4,001 B 直接拒绝且不截断', async () => {
  const s = 'a'.repeat(4001);
  assert.equal(Buffer.byteLength(s, 'utf8'), 4001);
  const res = await callMockStdioOnce(
    JSON.stringify({ id: 8, method: 'query_mock_recovery_point', params: { workspace_alias: s } }),
  );
  assert.equal(res.ok, true);
  assert.equal(res.response.ok, false);
  assert.equal(res.response.error.code, 'INPUT_TOO_LONG');
  assert.equal(res.response.error.actualBytes, 4001);
  assert.equal(res.response.error.maxBytes, MAX_INPUT_UTF8_BYTES);
});

test('09. UTF-8 3 字节中文边界 3,999 B（1333 个汉字）允许通过', () => {
  const s = '文'.repeat(1333);
  assert.equal(Buffer.byteLength(s, 'utf8'), 3999);
  const res = validateWorkspaceAlias(s);
  assert.equal(res.ok, true);
  assert.equal(res.actualBytes, 3999);
});

test('10. UTF-8 3 字节中文+ASCII 精确 4,000 B 允许通过', () => {
  const s = '文'.repeat(1333) + 'a';
  assert.equal(Buffer.byteLength(s, 'utf8'), 4000);
  const res = validateWorkspaceAlias(s);
  assert.equal(res.ok, true);
  assert.equal(res.actualBytes, 4000);
});

test('11. UTF-8 3 字节中文+ASCII 4,001 B（字符数仅 1335 <= 4000）必须按 UTF-8 字节拒绝', () => {
  const s = '文'.repeat(1333) + 'ab';
  assert.equal(s.length, 1335);
  assert.equal(Buffer.byteLength(s, 'utf8'), 4001);
  const res = validateWorkspaceAlias(s);
  assert.equal(res.ok, false);
  assert.equal(res.code, 'INPUT_TOO_LONG');
  assert.equal(res.actualBytes, 4001);
});

test('12. UTF-8 4 字节字符边界：4,000 B 通过、4,001 B 拒绝（防 UTF-16 length 误放行）', () => {
  const exact4000 = '🧪'.repeat(1000);
  assert.equal(exact4000.length, 2000);
  assert.equal(Buffer.byteLength(exact4000, 'utf8'), 4000);
  assert.equal(validateWorkspaceAlias(exact4000).ok, true);

  const over4001 = exact4000 + 'z';
  assert.equal(over4001.length, 2001);
  assert.equal(Buffer.byteLength(over4001, 'utf8'), 4001);
  const rejected = validateWorkspaceAlias(over4001);
  assert.equal(rejected.ok, false);
  assert.equal(rejected.code, 'INPUT_TOO_LONG');
  assert.equal(rejected.actualBytes, 4001);
});

test('13. 保留词合规检查：整词命中所有核心保留词均被拒绝', () => {
  for (const word of ['auto', 'default', 'admin', 'root', 'system', 'lingohub', 'claude', 'cage', 'recovery', 'exec']) {
    assert.equal(RESERVED_WORDS.has(word), true);
    const res = validateWorkspaceAlias(word);
    assert.equal(res.ok, false, `保留词 ${word} 应被拒绝`);
    assert.equal(res.code, 'RESERVED_WORD');
  }
});

test('14. 保留词合规检查：大小写变形与连字符/下划线/点号组合段均被拒绝', () => {
  for (const variant of ['Admin', 'WS-ADMIN-01', 'my_claude_ws', 'lingohub.test', 'dashboard/01', 'CAGE_DATA']) {
    const res = validateWorkspaceAlias(variant);
    assert.equal(res.ok, false, `保留词变体 ${variant} 应被拒绝`);
    assert.equal(res.code, 'RESERVED_WORD');
  }
});

test('15. 合法非保留词虚构别名放行', () => {
  for (const okAlias of ['ws-sandbox-alpha', 'proj-mock-01', 'team-beta-02', '工作区样本A']) {
    const res = validateWorkspaceAlias(okAlias);
    assert.equal(res.ok, true, `合法别名 ${okAlias} 应通过`);
  }
});

test('16. 禁用物理 \\r（CRLF 行尾 0x0D 0x0A）经真实 stdio 发送必须被拦截为 FORBIDDEN_CR', async () => {
  const frameWithCr =
    JSON.stringify({
      id: 16,
      method: 'query_mock_recovery_point',
      params: { workspace_alias: 'ws-with-point' },
    }) + '\r\n';
  const res = await callMockStdioOnce(frameWithCr);
  assert.equal(res.ok, true);
  assert.equal(res.response.ok, false);
  assert.equal(res.response.error.code, 'FORBIDDEN_CR');
});

test('17. 禁用 JSON 转义 \\r（\\u000d）进入 workspace_alias 必须被拦截为 FORBIDDEN_CR', async () => {
  const raw = '{"id":17,"method":"query_mock_recovery_point","params":{"workspace_alias":"ws\\rpoint"}}';
  const res = await callMockStdioOnce(raw);
  assert.equal(res.ok, true);
  assert.equal(res.response.ok, false);
  assert.equal(res.response.error.code, 'FORBIDDEN_CR');
});

test('18. 禁用 Unicode Cc 控制字符（NUL/TAB/LF/ESC/DEL/NEL）全部拒绝', () => {
  const ccChars = [
    '\u0000',
    '\u0009',
    '\u000A',
    '\u001B',
    '\u007F',
    '\u0085',
  ];
  for (const ch of ccChars) {
    const res = validateWorkspaceAlias(`ws-${ch}-01`);
    assert.equal(res.ok, false);
    assert.equal(res.code, 'FORBIDDEN_UNICODE_Cc');
  }
});

test('19. 禁用 Unicode Cf 不可见格式与双向欺骗字符（ZWSP/RLO/LRI/BOM/Tag）全部拒绝', () => {
  const cfChars = [
    '\u00AD',
    '\u061C',
    '\u200B',
    '\u200F',
    '\u202E',
    '\u2066',
    '\u2069',
    '\uFEFF',
    '\u{E0020}',
  ];
  for (const ch of cfChars) {
    const res = validateWorkspaceAlias(`ws-${ch}-01`);
    assert.equal(res.ok, false);
    assert.equal(res.code, 'FORBIDDEN_UNICODE_Cf');
  }
});

test('20. 禁用 Unicode Zl (U+2028) 与 Zp (U+2029) 分隔符拒绝', () => {
  const zl = validateWorkspaceAlias('ws-\u2028-01');
  assert.equal(zl.ok, false);
  assert.equal(zl.code, 'FORBIDDEN_UNICODE_Zl');

  const zp = validateWorkspaceAlias('ws-\u2029-01');
  assert.equal(zp.ok, false);
  assert.equal(zp.code, 'FORBIDDEN_UNICODE_Zp');
});

test('21. raw stdio 帧外层夹带不可见字符（U+200B / U+2028 / U+202E）直接拒绝', () => {
  const rawWithZws = '{"id":21,\u200B"method":"query_mock_recovery_point","params":{"workspace_alias":"ws-empty"}}';
  const out = handleRawFrame(rawWithZws);
  assert.equal(out.ok, false);
  assert.equal(out.error.code, 'FORBIDDEN_UNICODE_Cf');
});

test('22. 单 stdio 超时失败处理：超时即失败并强杀子进程，不自动重试', async () => {
  const req = JSON.stringify({
    id: 22,
    method: 'query_mock_recovery_point',
    params: { workspace_alias: 'ws-with-point', simulate_delay_ms: 800 },
  });
  const startedAt = Date.now();
  const res = await callMockStdioOnce(req, { timeoutMs: 120 });
  const elapsed = Date.now() - startedAt;
  assert.equal(res.ok, false);
  assert.equal(res.timedOut, true);
  assert.equal(res.error.code, 'STDIO_TIMEOUT');
  assert.ok(elapsed < 700, `超时应快速失败而不是等待完整延迟 (${elapsed}ms)`);
});

test('23. 正常单次 stdio 响应无额外延迟且在 EOF 后干净结束', async () => {
  const req = JSON.stringify({
    id: 23,
    method: 'query_mock_recovery_point',
    params: { workspace_alias: 'ws-demo-ready', simulate_delay_ms: 0 },
  });
  const res = await callMockStdioOnce(req, { timeoutMs: 2000 });
  assert.equal(res.ok, true);
  assert.equal(res.timedOut, false);
  assert.strictEqual(res.response.result.has_recovery_point, true);
});

test('24. 拒绝未知方法与任何变更/写/执行/恢复类方法', async () => {
  for (const method of ['apply_recovery', 'write_file', 'exec_command', 'sync_cookies', 'unknown_tool']) {
    const req = JSON.stringify({
      id: 24,
      method,
      params: { workspace_alias: 'ws-with-point' },
    });
    const res = await callMockStdioOnce(req);
    assert.equal(res.ok, true);
    assert.equal(res.response.ok, false);
    assert.equal(res.response.error.code, 'UNKNOWN_OR_FORBIDDEN_METHOD');
  }
});

test('25. 拒绝未声明额外参数字段与空/非字符串 workspace_alias', () => {
  const extraParam = handleRawFrame(
    JSON.stringify({
      id: 25,
      method: 'query_mock_recovery_point',
      params: { workspace_alias: 'ws-empty', extra_flag: true },
    }),
  );
  assert.equal(extraParam.ok, false);
  assert.equal(extraParam.error.code, 'UNKNOWN_PARAM');

  for (const badAlias of ['', '   ', null, 123, {}]) {
    const bad = validateWorkspaceAlias(badAlias);
    assert.equal(bad.ok, false);
  }
});

test('26. 零共享文件验证：实验目录仅包含预期清单、服务端与契约测试，运行前后无新文件落地', () => {
  const before = fs.readdirSync(__dirname).sort();
  const out = handleRawFrame(
    JSON.stringify({
      id: 26,
      method: 'query_mock_recovery_point',
      params: { workspace_alias: 'ws-with-point' },
    }),
  );
  assert.equal(out.ok, true);
  const after = fs.readdirSync(__dirname).sort();
  assert.deepEqual(after, before);
  assert.deepEqual(after, ['contract.test.mjs', 'manifest.json', 'mock_stdio.mjs']);
});

test('27. 零监听端口与零外网连接验证：mock_stdio.mjs 响应不含 URL/IP:port 且无端口监听', async () => {
  const res = await callMockStdioOnce(
    JSON.stringify({
      id: 27,
      method: 'query_mock_recovery_point',
      params: { workspace_alias: 'ws-sandbox-alpha' },
    }),
  );
  assert.equal(res.ok, true);
  const serializedResult = JSON.stringify(res.response.result);
  assert.doesNotMatch(serializedResult, /https?:\/\/|ws:\/\/|127\.0\.0\.1|0\.0\.0\.0|localhost:\d+/);
  const manifestDump = JSON.stringify(MANIFEST);
  assert.doesNotMatch(manifestDump, /https?:\/\/|ws:\/\/|127\.0\.0\.1|0\.0\.0\.0/);
  assert.equal(MANIFEST.isolation_guarantees.listening_ports, false);
  assert.equal(MANIFEST.isolation_guarantees.network_outbound, false);
});

test('28. 不混用主力账号验证：输入输出及清单绝不出现账号、邮箱、Token 或 Cookie 字段', async () => {
  const res = await callMockStdioOnce(
    JSON.stringify({
      id: 28,
      method: 'query_mock_recovery_point',
      params: { workspace_alias: 'ws-with-point' },
    }),
  );
  const dump = JSON.stringify(res.response) + JSON.stringify(MANIFEST);
  assert.doesNotMatch(dump, /@(?!example\.invalid)|__Secure-1PSID|apiKey|access_token|refresh_token/i);
  assert.deepEqual(Object.keys(res.response.result).sort(), ['has_recovery_point', 'synthetic']);
});

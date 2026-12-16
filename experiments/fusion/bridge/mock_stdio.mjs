import { pathToFileURL } from 'node:url';

/**
 * P2-02 最小布尔值私有插件实验：独立 stdio NDJSON 模拟服务。
 *
 * 绝对隔离保证：
 * - 零文件读写、零共享文件、零网络请求、零监听端口
 * - 零真实宿主、零真实账号/凭据、零手机/ADB、零子进程/系统命令、零恢复执行能力
 * - 仅提供一个只读布尔查询工具 `query_mock_recovery_point`
 */

export const MAX_INPUT_UTF8_BYTES = 4000;
export const MAX_RAW_FRAME_BYTES = 32768;
export const UNICODE_TABLE_VERSION = '16.0.0';

// Unicode 16.0.0 UAX #44 DerivedGeneralCategory.txt 全量 Cc / Cf / Zl / Zp 区间表
export const FORBIDDEN_UNICODE_RANGES = [
  [0x0000, 0x001f, 'Cc'],
  [0x007f, 0x009f, 'Cc'],
  [0x00ad, 0x00ad, 'Cf'],
  [0x0600, 0x0605, 'Cf'],
  [0x061c, 0x061c, 'Cf'],
  [0x06dd, 0x06dd, 'Cf'],
  [0x070f, 0x070f, 'Cf'],
  [0x0890, 0x0891, 'Cf'],
  [0x08e2, 0x08e2, 'Cf'],
  [0x180e, 0x180e, 'Cf'],
  [0x200b, 0x200f, 'Cf'],
  [0x2028, 0x2028, 'Zl'],
  [0x2029, 0x2029, 'Zp'],
  [0x202a, 0x202e, 'Cf'],
  [0x2060, 0x2064, 'Cf'],
  [0x2066, 0x206f, 'Cf'],
  [0xfeff, 0xfeff, 'Cf'],
  [0xfff9, 0xfffb, 'Cf'],
  [0x110bd, 0x110bd, 'Cf'],
  [0x110cd, 0x110cd, 'Cf'],
  [0x13430, 0x1343f, 'Cf'],
  [0x1bca0, 0x1bca3, 'Cf'],
  [0x1d173, 0x1d17a, 'Cf'],
  [0xe0001, 0xe0001, 'Cf'],
  [0xe0020, 0xe007f, 'Cf'],
];

export const RESERVED_WORDS = new Set([
  'auto',
  'default',
  'admin',
  'root',
  'system',
  'lingohub',
  'claude',
  'cage',
  'recovery',
  'restore',
  'exec',
  'shell',
  'main',
  'dashboard',
  'approve',
  'ball',
  'edge-dock',
  'ball-menu',
  'secrets',
  'token',
  'cookie',
  'null',
  'undefined',
  'true',
  'false',
  'localhost',
]);

// 仅内置虚构工作区别名映射（无任何真实路径或宿主状态）
const FICTIONAL_RECOVERY_POINTS = new Map([
  ['ws-with-point', true],
  ['ws-demo-ready', true],
  ['ws-sandbox-alpha', true],
  ['ws-empty', false],
  ['proj-mock-01', false],
]);

export function classifyForbiddenCodePoint(cp) {
  let lo = 0;
  let hi = FORBIDDEN_UNICODE_RANGES.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const [start, end, cat] = FORBIDDEN_UNICODE_RANGES[mid];
    if (cp < start) {
      hi = mid - 1;
    } else if (cp > end) {
      lo = mid + 1;
    } else {
      return cat;
    }
  }
  return null;
}

export function findForbiddenChar(text) {
  let byteOffset = 0;
  for (const ch of text) {
    const cp = ch.codePointAt(0);
    if (cp === 0x0d) {
      return {
        code: 'FORBIDDEN_CR',
        category: 'Cc',
        codePoint: cp,
        byteOffset,
        message: '输入包含禁止的回车符 (\\r, U+000D)，已拒绝',
      };
    }
    const cat = classifyForbiddenCodePoint(cp);
    if (cat !== null) {
      return {
        code: `FORBIDDEN_UNICODE_${cat}`,
        category: cat,
        codePoint: cp,
        byteOffset,
        message: `输入包含禁止的 Unicode ${cat} 字符 U+${cp.toString(16).toUpperCase().padStart(4, '0')}，已拒绝`,
      };
    }
    byteOffset += Buffer.byteLength(ch, 'utf8');
  }
  return null;
}

export function checkReservedWordViolation(alias) {
  const normalized = alias.trim().toLowerCase();
  if (RESERVED_WORDS.has(normalized)) {
    return normalized;
  }
  const tokens = normalized.split(/[-_./:\\\s]+/).filter(Boolean);
  for (const tok of tokens) {
    if (RESERVED_WORDS.has(tok)) {
      return tok;
    }
  }
  return null;
}

export function validateWorkspaceAlias(alias) {
  if (typeof alias !== 'string') {
    return {
      ok: false,
      code: 'INVALID_TYPE',
      message: 'workspace_alias 必须为字符串',
    };
  }
  const forbidden = findForbiddenChar(alias);
  if (forbidden) {
    return { ok: false, ...forbidden };
  }
  const actualBytes = Buffer.byteLength(alias, 'utf8');
  if (actualBytes > MAX_INPUT_UTF8_BYTES) {
    return {
      ok: false,
      code: 'INPUT_TOO_LONG',
      actualBytes,
      maxBytes: MAX_INPUT_UTF8_BYTES,
      message: `输入 UTF-8 字节数超限（实际 ${actualBytes} B，上限 ${MAX_INPUT_UTF8_BYTES} B），已直接拒绝`,
    };
  }
  if (alias.trim().length === 0) {
    return {
      ok: false,
      code: 'EMPTY_INPUT',
      message: 'workspace_alias 不能为空',
    };
  }
  const reserved = checkReservedWordViolation(alias);
  if (reserved !== null) {
    return {
      ok: false,
      code: 'RESERVED_WORD',
      reservedWord: reserved,
      message: `workspace_alias 命中保留词 "${reserved}"，已拒绝`,
    };
  }
  return { ok: true, actualBytes };
}

export function handleRawFrame(rawLine) {
  const frameBytes = Buffer.byteLength(rawLine, 'utf8');
  if (frameBytes > MAX_RAW_FRAME_BYTES) {
    return {
      id: null,
      ok: false,
      error: {
        code: 'FRAME_TOO_LONG',
        message: `单帧字节数超限（${frameBytes} > ${MAX_RAW_FRAME_BYTES}）`,
      },
    };
  }

  const rawForbidden = findForbiddenChar(rawLine);
  if (rawForbidden) {
    return {
      id: null,
      ok: false,
      error: {
        code: rawForbidden.code,
        category: rawForbidden.category,
        codePoint: rawForbidden.codePoint,
        message: rawForbidden.message,
      },
    };
  }

  let req;
  try {
    req = JSON.parse(rawLine);
  } catch {
    return {
      id: null,
      ok: false,
      error: { code: 'INVALID_JSON', message: '请求必须是合法单行 JSON' },
    };
  }

  if (!req || typeof req !== 'object' || Array.isArray(req)) {
    return {
      id: null,
      ok: false,
      error: { code: 'INVALID_REQUEST', message: '请求体必须为 JSON 对象' },
    };
  }

  const id = req.id ?? null;

  if (req.method === 'tools/list') {
    return {
      id,
      ok: true,
      result: {
        tools: [
          {
            name: 'query_mock_recovery_point',
            readOnlyHint: true,
            mutates: false,
            maxUtf8Bytes: MAX_INPUT_UTF8_BYTES,
          },
        ],
      },
    };
  }

  if (req.method !== 'query_mock_recovery_point') {
    return {
      id,
      ok: false,
      error: {
        code: 'UNKNOWN_OR_FORBIDDEN_METHOD',
        message: '仅允许只读布尔查询方法 query_mock_recovery_point',
      },
    };
  }

  const params = req.params;
  if (!params || typeof params !== 'object' || Array.isArray(params)) {
    return {
      id,
      ok: false,
      error: { code: 'INVALID_PARAMS', message: 'params 必须为 JSON 对象' },
    };
  }

  for (const key of Object.keys(params)) {
    if (key !== 'workspace_alias' && key !== 'simulate_delay_ms') {
      return {
        id,
        ok: false,
        error: {
          code: 'UNKNOWN_PARAM',
          message: `存在未声明的参数字段: ${key}`,
        },
      };
    }
  }

  const check = validateWorkspaceAlias(params.workspace_alias);
  if (!check.ok) {
    return {
      id,
      ok: false,
      error: {
        code: check.code,
        message: check.message,
        actualBytes: check.actualBytes,
        maxBytes: check.maxBytes,
        category: check.category,
        codePoint: check.codePoint,
        reservedWord: check.reservedWord,
      },
    };
  }

  const delayMs = params.simulate_delay_ms;
  if (
    delayMs !== undefined &&
    (typeof delayMs !== 'number' || !Number.isFinite(delayMs) || delayMs < 0 || delayMs > 10000)
  ) {
    return {
      id,
      ok: false,
      error: {
        code: 'INVALID_DELAY',
        message: 'simulate_delay_ms 必须为 0..10000 之间的有限数字',
      },
    };
  }

  const hasPoint = Boolean(FICTIONAL_RECOVERY_POINTS.get(params.workspace_alias) ?? false);
  return {
    id,
    ok: true,
    delayMs: delayMs ?? 0,
    result: {
      has_recovery_point: hasPoint,
      synthetic: true,
    },
  };
}

function startStdioLoop() {
  let buffered = Buffer.alloc(0);
  let closed = false;
  const activeTimers = new Set();

  function emitLine(obj) {
    if (closed) return;
    process.stdout.write(`${JSON.stringify(obj)}\n`);
  }

  const scheduleOutcome = (outcome) => {
    const delayMs = outcome.delayMs ?? 0;
    const cleanOutcome =
      outcome.delayMs !== undefined
        ? { id: outcome.id, ok: outcome.ok, result: outcome.result }
        : outcome;

    if (delayMs > 0) {
      const timer = setTimeout(() => {
        activeTimers.delete(timer);
        emitLine(cleanOutcome);
      }, delayMs);
      activeTimers.add(timer);
    } else {
      emitLine(cleanOutcome);
    }
  };

  process.stdin.on('data', (chunk) => {
    const bufChunk = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, 'utf8');
    buffered = Buffer.concat([buffered, bufChunk]);

    // 防止恶意无换行超长流耗尽内存
    if (buffered.length > MAX_RAW_FRAME_BYTES && !buffered.includes(0x0a)) {
      emitLine({
        id: null,
        ok: false,
        error: {
          code: 'FRAME_TOO_LONG',
          message: `未换行输入超过 ${MAX_RAW_FRAME_BYTES} 字节上限，已断开`,
        },
      });
      buffered = Buffer.alloc(0);
      process.exitCode = 1;
      process.stdin.destroy();
      return;
    }

    let nlIdx = buffered.indexOf(0x0a);
    while (nlIdx !== -1) {
      const lineBuf = buffered.subarray(0, nlIdx);
      buffered = buffered.subarray(nlIdx + 1);
      const rawLine = lineBuf.toString('utf8');
      if (rawLine.length > 0) {
        scheduleOutcome(handleRawFrame(rawLine));
      }
      nlIdx = buffered.indexOf(0x0a);
    }
  });

  process.stdin.on('end', () => {
    if (buffered.length > 0) {
      const rawLine = buffered.toString('utf8');
      buffered = Buffer.alloc(0);
      scheduleOutcome(handleRawFrame(rawLine));
    }
  });

  process.stdout.on('error', () => {
    closed = true;
    for (const t of activeTimers) {
      clearTimeout(t);
    }
    activeTimers.clear();
  });
}

// 仅在作为独立 stdio 子进程启动时进入事件循环，供测试既可 spawn 又可纯导入校验
if (process.argv[1] && pathToFileURL(process.argv[1]).href.toLowerCase() === import.meta.url.toLowerCase()) {
  startStdioLoop();
}

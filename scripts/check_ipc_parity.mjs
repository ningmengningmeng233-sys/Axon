import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const EDITIONS = Object.freeze(['full', 'rules_only', 'multi_only', 'lite_base']);

export const EDITION_FEATURE_MATRIX = Object.freeze({
  full: Object.freeze({ 'agent-rules': true, 'multi-instance': true }),
  rules_only: Object.freeze({ 'agent-rules': true, 'multi-instance': false }),
  multi_only: Object.freeze({ 'agent-rules': false, 'multi-instance': true }),
  lite_base: Object.freeze({ 'agent-rules': false, 'multi-instance': false }),
});

/**
 * 能力表驱动的必需核心命令（所有分版均必须存在，防两侧同步误删）。
 */
export const REQUIRED_CORE_COMMANDS = Object.freeze([
  'get_app_state',
  'switch_workspace',
  'resolve_approval',
  'save_settings',
  'trigger_kill_switch',
  'release_kill_switch',
  'reset_mcp_token',
  'open_dashboard_window',
  'close_dashboard_window',
  'check_app_update',
  'apply_app_update',
  'get_update_status',
  'quit_app',
]);

/**
 * 分版功能模块命令清单（用于校验启用版必含、裁剪版禁含；
 * 实际前后端命令集合各自从真实源码与条件编译块独立提取，绝不拿本表与自身比较）。
 */
export const FEATURE_COMMAND_TABLE = Object.freeze({
  'agent-rules': Object.freeze([
    'open_dashboard_rules',
    'consume_dashboard_rules_nav',
    'agent_rules_get_state',
    'agent_rules_read_target',
    'agent_rules_register_custom_target',
    'agent_rules_remove_custom_target',
    'agent_rules_preview_plan',
    'agent_rules_commit_plan',
    'agent_rules_recover_transaction',
    'agent_rules_list_backups',
    'agent_rules_preview_restore',
    'agent_rules_preset_action',
    'agent_rules_scan_workspace',
    'agent_rules_cancel_scan',
    'agent_rules_draft_sync',
    'agent_rules_draft_close_ack',
    'agent_rules_draft_clear',
  ]),
  'multi-instance': Object.freeze([
    'multi_instance_list_summary',
    'multi_instance_catalog',
    'multi_instance_list',
    'multi_instance_preflight',
    'multi_instance_create',
    'multi_instance_update',
    'multi_instance_launch',
    'multi_instance_health_check',
    'multi_instance_shortcut_action',
    'multi_instance_remove',
    'multi_instance_zcode_repair_preview',
    'multi_instance_zcode_repair_apply',
    'multi_instance_zcode_repair_restore',
  ]),
});

export const SENSITIVE_FEATURE_PATTERNS = Object.freeze({
  'agent-rules': /^(?:agent_rules_|open_dashboard_rules$|consume_dashboard_rules_nav$)/,
  'multi-instance': /^multi_instance_/,
});

const FE_GUARD_TO_FEATURE = Object.freeze({
  HAS_FEAT_RULES: 'agent-rules',
  HAS_FEAT_MULTI_INSTANCE: 'multi-instance',
});

const DEFAULT_RUST_CFG_ENV = Object.freeze({
  platform: 'windows',
  features: new Set(['custom-protocol', 'fusion-b04', 'fusion-p1', 'private-ext']),
});

function resolveEditionFeatures(editionOrFlags) {
  if (typeof editionOrFlags === 'string') {
    const entry = EDITION_FEATURE_MATRIX[editionOrFlags];
    if (!entry) {
      throw new Error(`Unknown edition "${editionOrFlags}" (expected one of: ${EDITIONS.join(', ')})`);
    }
    return entry;
  }
  if (editionOrFlags && typeof editionOrFlags === 'object') {
    return {
      'agent-rules': Boolean(editionOrFlags['agent-rules']),
      'multi-instance': Boolean(editionOrFlags['multi-instance']),
    };
  }
  throw new Error(`Invalid edition descriptor: ${String(editionOrFlags)}`);
}

function skipStringLiteral(src, startIdx) {
  const quote = src[startIdx];
  let i = startIdx + 1;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '\\') {
      i += 2;
      continue;
    }
    if (ch === quote) {
      return i + 1;
    }
    i += 1;
  }
  return src.length;
}

function skipTemplateLiteral(src, startIdx) {
  let i = startIdx + 1;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '\\') {
      i += 2;
      continue;
    }
    if (ch === '$' && src[i + 1] === '{') {
      i += 2;
      let depth = 1;
      while (i < src.length && depth > 0) {
        const c = src[i];
        if (c === "'" || c === '"') {
          i = skipStringLiteral(src, i);
        } else if (c === '`') {
          i = skipTemplateLiteral(src, i);
        } else if (c === '/' && src[i + 1] === '/') {
          i = src.indexOf('\n', i);
          if (i < 0) return src.length;
        } else if (c === '/' && src[i + 1] === '*') {
          const end = src.indexOf('*/', i + 2);
          if (end < 0) return src.length;
          i = end + 2;
        } else {
          if (c === '{') depth += 1;
          else if (c === '}') depth -= 1;
          i += 1;
        }
      }
      continue;
    }
    if (ch === '`') {
      return i + 1;
    }
    i += 1;
  }
  return src.length;
}

function findMatchingDelim(src, openIdx, openChar, closeChar, { supportTemplate = true } = {}) {
  let depth = 0;
  let i = openIdx;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "'" || ch === '"') {
      // Avoid mis-parsing Rust lifetimes ('a) as char literals when template mode is off
      if (!supportTemplate && ch === "'") {
        const nextIsEscape = src[i + 1] === '\\';
        const isCharLit = nextIsEscape
          ? src[i + 3] === "'" || src[i + 4] === "'"
          : src[i + 2] === "'";
        if (!isCharLit) {
          i += 1;
          continue;
        }
      }
      i = skipStringLiteral(src, i);
      continue;
    }
    if (supportTemplate && ch === '`') {
      i = skipTemplateLiteral(src, i);
      continue;
    }
    if (ch === '/' && src[i + 1] === '/') {
      const nl = src.indexOf('\n', i + 2);
      if (nl < 0) return -1;
      i = nl + 1;
      continue;
    }
    if (ch === '/' && src[i + 1] === '*') {
      const end = src.indexOf('*/', i + 2);
      if (end < 0) return -1;
      i = end + 2;
      continue;
    }
    if (ch === openChar) depth += 1;
    else if (ch === closeChar) {
      depth -= 1;
      if (depth === 0) return i;
    }
    i += 1;
  }
  return -1;
}

function splitTopLevelObjectEntries(objBody) {
  const entries = [];
  let start = 0;
  let braceDepth = 0;
  let parenDepth = 0;
  let bracketDepth = 0;
  let angleDepth = 0;
  let i = 0;

  while (i < objBody.length) {
    const ch = objBody[i];
    if (ch === "'" || ch === '"') {
      i = skipStringLiteral(objBody, i);
      continue;
    }
    if (ch === '`') {
      i = skipTemplateLiteral(objBody, i);
      continue;
    }
    if (ch === '/' && objBody[i + 1] === '/') {
      const nl = objBody.indexOf('\n', i + 2);
      if (nl < 0) break;
      i = nl + 1;
      continue;
    }
    if (ch === '/' && objBody[i + 1] === '*') {
      const end = objBody.indexOf('*/', i + 2);
      if (end < 0) break;
      i = end + 2;
      continue;
    }
    if (ch === '{') braceDepth += 1;
    else if (ch === '}') braceDepth -= 1;
    else if (ch === '(') parenDepth += 1;
    else if (ch === ')') parenDepth -= 1;
    else if (ch === '[') bracketDepth += 1;
    else if (ch === ']') bracketDepth -= 1;
    else if (ch === '<') angleDepth += 1;
    else if (ch === '>') {
      // Do not decrement for `=>` arrow token
      if (objBody[i - 1] !== '=' && angleDepth > 0) angleDepth -= 1;
    } else if (
      ch === ','
      && braceDepth === 0
      && parenDepth === 0
      && bracketDepth === 0
      && angleDepth === 0
    ) {
      const chunk = objBody.slice(start, i);
      if (chunk.trim()) entries.push(chunk);
      start = i + 1;
    }
    i += 1;
  }

  const tail = objBody.slice(start);
  if (tail.trim()) entries.push(tail);
  return entries;
}

function stripCommentsPreserveFeatureTags(chunk) {
  const tags = [];
  let code = '';
  let i = 0;
  while (i < chunk.length) {
    const ch = chunk[i];
    if (ch === "'" || ch === '"') {
      const end = skipStringLiteral(chunk, i);
      code += chunk.slice(i, end);
      i = end;
      continue;
    }
    if (ch === '`') {
      const end = skipTemplateLiteral(chunk, i);
      code += chunk.slice(i, end);
      i = end;
      continue;
    }
    if (ch === '/' && chunk[i + 1] === '/') {
      const nl = chunk.indexOf('\n', i + 2);
      const commentEnd = nl < 0 ? chunk.length : nl;
      const commentText = chunk.slice(i + 2, commentEnd);
      const m = commentText.match(/@feature:([a-z0-9_-]+)/i);
      if (m) tags.push(m[1]);
      code += '\n';
      i = nl < 0 ? chunk.length : nl + 1;
      continue;
    }
    if (ch === '/' && chunk[i + 1] === '*') {
      const end = chunk.indexOf('*/', i + 2);
      const commentEnd = end < 0 ? chunk.length : end;
      const commentText = chunk.slice(i + 2, commentEnd);
      const m = commentText.match(/@feature:([a-z0-9_-]+)/i);
      if (m) tags.push(m[1]);
      code += ' ';
      i = end < 0 ? chunk.length : end + 2;
      continue;
    }
    code += ch;
    i += 1;
  }
  return { code, tags };
}

function findTopLevelTernary(expr) {
  let parenDepth = 0;
  let braceDepth = 0;
  let bracketDepth = 0;
  let angleDepth = 0;
  let qIdx = -1;
  let nestedTernary = 0;
  let i = 0;

  while (i < expr.length) {
    const ch = expr[i];
    if (ch === "'" || ch === '"') {
      i = skipStringLiteral(expr, i);
      continue;
    }
    if (ch === '`') {
      i = skipTemplateLiteral(expr, i);
      continue;
    }
    if (ch === '(') parenDepth += 1;
    else if (ch === ')') parenDepth -= 1;
    else if (ch === '{') braceDepth += 1;
    else if (ch === '}') braceDepth -= 1;
    else if (ch === '[') bracketDepth += 1;
    else if (ch === ']') bracketDepth -= 1;
    else if (ch === '<') angleDepth += 1;
    else if (ch === '>') {
      if (expr[i - 1] !== '=' && angleDepth > 0) angleDepth -= 1;
    } else if (parenDepth === 0 && braceDepth === 0 && bracketDepth === 0 && angleDepth === 0) {
      if (ch === '?') {
        const isOptChain = expr[i + 1] === '.';
        const isNullish = expr[i + 1] === '?';
        if (isOptChain || isNullish) {
          i += 2;
          continue;
        }
        if (qIdx < 0) {
          qIdx = i;
        } else {
          nestedTernary += 1;
        }
      } else if (ch === ':' && qIdx >= 0) {
        if (nestedTernary === 0) {
          return {
            cond: expr.slice(0, qIdx).trim(),
            whenTrue: expr.slice(qIdx + 1, i).trim(),
            whenFalse: expr.slice(i + 1).trim(),
          };
        }
        nestedTernary -= 1;
      }
    }
    i += 1;
  }
  return null;
}

function findBodyAfterArrow(entryCode) {
  let parenDepth = 0;
  let braceDepth = 0;
  let bracketDepth = 0;
  let i = 0;
  while (i < entryCode.length) {
    const ch = entryCode[i];
    if (ch === "'" || ch === '"') {
      i = skipStringLiteral(entryCode, i);
      continue;
    }
    if (ch === '`') {
      i = skipTemplateLiteral(entryCode, i);
      continue;
    }
    if (ch === '(') parenDepth += 1;
    else if (ch === ')') parenDepth -= 1;
    else if (ch === '{') braceDepth += 1;
    else if (ch === '}') braceDepth -= 1;
    else if (ch === '[') bracketDepth += 1;
    else if (ch === ']') bracketDepth -= 1;
    else if (
      ch === '='
      && entryCode[i + 1] === '>'
      && parenDepth === 0
      && braceDepth === 0
      && bracketDepth === 0
    ) {
      return entryCode.slice(i + 2).trim();
    }
    i += 1;
  }
  const colonIdx = entryCode.indexOf(':');
  return colonIdx >= 0 ? entryCode.slice(colonIdx + 1).trim() : entryCode.trim();
}

function evalFeFeatureGuard(cond, featureFlags) {
  const m = cond.match(/^(!)?\s*(HAS_FEAT_RULES|HAS_FEAT_MULTI_INSTANCE)\s*$/);
  if (!m) return null;
  const negated = Boolean(m[1]);
  const feat = FE_GUARD_TO_FEATURE[m[2]];
  const enabled = Boolean(featureFlags[feat]);
  return { feature: feat, active: negated ? !enabled : enabled };
}

function extractInvokeNames(codeFragment) {
  const out = [];
  const re = /(?:\b[zc]|\binvokeCmd|\binvoke)\s*<[^>]+>\s*\(\s*['"]([^'"]+)['"]/g;
  for (const m of codeFragment.matchAll(re)) {
    const cmd = m[1];
    if (!cmd.startsWith('plugin:')) out.push(cmd);
  }
  return out;
}

/**
 * 从前端 `src/shared/ipc/client.ts` 的 `export const ipc = { ... };` 中，
 * 按真实 `// @feature:<feat>` 标注与 `HAS_FEAT_RULES` / `HAS_FEAT_MULTI_INSTANCE`
 * 条件分支独立提取指定分版实际会调用的命令集合。
 */
export function extractFrontendCommandsByEdition(feSource, edition = 'full') {
  if (typeof feSource !== 'string') {
    throw new TypeError('extractFrontendCommandsByEdition expects frontend source text');
  }
  const featureFlags = resolveEditionFeatures(edition);
  const ipcDeclMatch = feSource.match(/export\s+const\s+ipc\s*=\s*\{/);
  if (!ipcDeclMatch) {
    throw new Error('Could not find "export const ipc = { ... };" in frontend IPC source');
  }
  const openBraceIdx = feSource.indexOf('{', ipcDeclMatch.index);
  const closeBraceIdx = findMatchingDelim(feSource, openBraceIdx, '{', '}', { supportTemplate: true });
  if (closeBraceIdx < 0) {
    throw new Error('Unterminated "export const ipc = { ... };" block in frontend IPC source');
  }

  const body = feSource.slice(openBraceIdx + 1, closeBraceIdx);
  const entries = splitTopLevelObjectEntries(body);
  const cmds = new Set();
  const duplicates = [];

  for (const rawEntry of entries) {
    const { code, tags } = stripCommentsPreserveFeatureTags(rawEntry);
    const uniqueTags = [...new Set(tags)];
    if (uniqueTags.length > 1) {
      throw new Error(`Multiple conflicting @feature tags on one IPC entry: ${uniqueTags.join(', ')}`);
    }
    const tagFeature = uniqueTags[0] || null;
    if (tagFeature && !(tagFeature in featureFlags)) {
      throw new Error(`Unknown @feature tag "${tagFeature}" in frontend IPC source`);
    }

    const propMatch = code.match(/^\s*([A-Za-z0-9_$]+)\s*:/);
    const propName = propMatch ? propMatch[1] : '<unknown>';
    const fnBody = findBodyAfterArrow(code);
    const ternary = findTopLevelTernary(fnBody);
    const guardEval = ternary ? evalFeFeatureGuard(ternary.cond, featureFlags) : null;

    if (tagFeature && guardEval && tagFeature !== guardEval.feature) {
      throw new Error(
        `Frontend IPC gate mismatch on "${propName}": @feature:${tagFeature} vs guard for ${guardEval.feature}`,
      );
    }

    let activeCode;
    if (guardEval) {
      // Evaluate the real JS conditional branch for this edition
      activeCode = guardEval.active ? ternary.whenTrue : ternary.whenFalse;
    } else if (tagFeature && !featureFlags[tagFeature]) {
      activeCode = '';
    } else {
      activeCode = fnBody;
    }

    for (const cmd of extractInvokeNames(activeCode)) {
      if (cmds.has(cmd)) {
        duplicates.push(`${cmd} (frontend:${propName})`);
      }
      cmds.add(cmd);
    }
  }

  if (duplicates.length > 0) {
    throw new Error(`Duplicate frontend IPC commands in edition "${edition}": ${duplicates.join(', ')}`);
  }

  return cmds;
}

// ── Rust #[cfg(...)] recursive-descent evaluator ───────────────────────────

function tokenizeCfgExpr(raw) {
  const tokens = [];
  let i = 0;
  while (i < raw.length) {
    const ch = raw[i];
    if (/\s/.test(ch)) {
      i += 1;
      continue;
    }
    if (ch === '(' || ch === ')' || ch === ',' || ch === '=') {
      tokens.push({ type: ch, value: ch });
      i += 1;
      continue;
    }
    if (ch === '"') {
      const end = skipStringLiteral(raw, i);
      tokens.push({ type: 'STR', value: raw.slice(i + 1, end - 1) });
      i = end;
      continue;
    }
    if (/[A-Za-z0-9_-]/.test(ch)) {
      let j = i;
      while (j < raw.length && /[A-Za-z0-9_-]/.test(raw[j])) j += 1;
      tokens.push({ type: 'IDENT', value: raw.slice(i, j) });
      i = j;
      continue;
    }
    throw new Error(`Unexpected token '${ch}' in Rust cfg expression: ${raw}`);
  }
  return tokens;
}

export function evalRustCfgExpr(rawExpr, { edition = 'full', platform = DEFAULT_RUST_CFG_ENV.platform, extraFeatures = DEFAULT_RUST_CFG_ENV.features } = {}) {
  const featureFlags = resolveEditionFeatures(edition);
  const activeFeatures = new Set(extraFeatures);
  for (const [feat, enabled] of Object.entries(featureFlags)) {
    if (enabled) activeFeatures.add(feat);
    else activeFeatures.delete(feat);
  }

  const tokens = tokenizeCfgExpr(rawExpr);
  let pos = 0;

  function peek() {
    return tokens[pos] || null;
  }

  function consume(expectedType) {
    const tok = tokens[pos];
    if (!tok || (expectedType && tok.type !== expectedType)) {
      throw new Error(`Expected ${expectedType} in cfg(${rawExpr}), got ${tok ? tok.value : 'EOF'}`);
    }
    pos += 1;
    return tok;
  }

  function parsePredicate() {
    const ident = consume('IDENT').value;
    if (peek()?.type === '(') {
      consume('(');
      const args = [];
      if (peek()?.type !== ')') {
        while (true) {
          args.push(parsePredicate());
          if (peek()?.type === ',') {
            consume(',');
            if (peek()?.type === ')') break;
          } else {
            break;
          }
        }
      }
      consume(')');
      if (ident === 'all') return args.every(Boolean);
      if (ident === 'any') return args.some(Boolean);
      if (ident === 'not') {
        if (args.length !== 1) {
          throw new Error(`cfg(not(...)) expects 1 argument in cfg(${rawExpr})`);
        }
        return !args[0];
      }
      return false;
    }
    if (peek()?.type === '=') {
      consume('=');
      const val = consume('STR').value;
      if (ident === 'feature') return activeFeatures.has(val);
      if (ident === 'target_os') return val === platform;
      if (ident === 'target_family') {
        if (val === 'windows') return platform === 'windows';
        if (val === 'unix') return platform === 'macos' || platform === 'linux';
      }
      return false;
    }
    if (ident === 'windows') return platform === 'windows';
    if (ident === 'unix') return platform === 'macos' || platform === 'linux';
    if (ident === 'test') return false;
    if (ident === 'debug_assertions') return false;
    return false;
  }

  const result = parsePredicate();
  if (pos !== tokens.length) {
    throw new Error(`Trailing tokens in cfg(${rawExpr})`);
  }
  return result;
}

/**
 * 从 Rust `ipc.rs`（及 `ext/real/ipc.rs`）源码中，按真实 `#[cfg(...)]` 条件编译属性
 * （支持行内属性、多行叠层属性、作用域块/函数属性，自动跳过 `#[cfg(test)]`）
 * 独立提取指定分版实际注册的 IPC 命令集合。
 */
export function extractBackendCommandsByEdition(backendSources, edition = 'full', opts = {}) {
  const sources = Array.isArray(backendSources)
    ? backendSources.map((s, idx) => (typeof s === 'string' ? { rel: `backend-${idx}`, content: s } : s))
    : [{ rel: 'backend-0', content: String(backendSources) }];

  const cmds = new Set();
  const duplicates = [];

  for (const srcInfo of sources) {
    const src = srcInfo.content;
    const scopeStack = []; // Array<{ active: boolean }>
    let pendingCfgActive = null; // boolean | null (ANDed across consecutive #[cfg(...)] attributes)
    let braceDepth = 0;
    let i = 0;

    const isScopeActive = () =>
      (scopeStack.length === 0 || scopeStack[scopeStack.length - 1].active)
      && (pendingCfgActive === null || pendingCfgActive);

    while (i < src.length) {
      const ch = src[i];

      // Skip comments
      if (ch === '/' && src[i + 1] === '/') {
        const nl = src.indexOf('\n', i + 2);
        if (nl < 0) break;
        i = nl + 1;
        continue;
      }
      if (ch === '/' && src[i + 1] === '*') {
        const end = src.indexOf('*/', i + 2);
        if (end < 0) break;
        i = end + 2;
        continue;
      }

      // Skip whitespace
      if (/\s/.test(ch)) {
        i += 1;
        continue;
      }

      // Handle Rust #[cfg(...)] attribute (ignore inner/other attributes without clearing pendingCfgActive)
      if (ch === '#' && src[i + 1] === '[') {
        const endBracket = findMatchingDelim(src, i + 1, '[', ']', { supportTemplate: false });
        if (endBracket < 0) {
          throw new Error(`Unterminated attribute in ${srcInfo.rel}`);
        }
        const attrBody = src.slice(i + 2, endBracket).trim();
        if (attrBody.startsWith('cfg(')) {
          const openParen = attrBody.indexOf('(');
          const closeParen = findMatchingDelim(attrBody, openParen, '(', ')', { supportTemplate: false });
          if (closeParen < 0) {
            throw new Error(`Unterminated cfg(...) in ${srcInfo.rel}: #[${attrBody}]`);
          }
          const expr = attrBody.slice(openParen + 1, closeParen).trim();
          const evalResult = evalRustCfgExpr(expr, { edition, ...opts });
          pendingCfgActive = pendingCfgActive === null ? evalResult : (pendingCfgActive && evalResult);
        }
        i = endBracket + 1;
        continue;
      }

      // Handle raw string / normal string literal
      if (ch === 'r' && (src[i + 1] === '"' || src[i + 1] === '#')) {
        let hashes = 0;
        let j = i + 1;
        while (src[j] === '#') {
          hashes += 1;
          j += 1;
        }
        if (src[j] === '"') {
          const closer = `"${'#'.repeat(hashes)}`;
          const endRaw = src.indexOf(closer, j + 1);
          i = endRaw < 0 ? src.length : endRaw + closer.length;
          continue;
        }
      }
      if (ch === '"') {
        i = skipStringLiteral(src, i);
        continue;
      }

      // Handle block scoping for `#[cfg(...)] fn ... { ... }`, `#[cfg(...)] mod tests { ... }`, or `#[cfg(...)] { ... }`
      if (ch === '{') {
        const parentActive = scopeStack.length === 0 ? true : scopeStack[scopeStack.length - 1].active;
        const thisActive = parentActive && (pendingCfgActive === null || pendingCfgActive);
        scopeStack.push({ active: thisActive, depth: braceDepth });
        braceDepth += 1;
        pendingCfgActive = null;
        i += 1;
        continue;
      }
      if (ch === '}') {
        braceDepth = Math.max(0, braceDepth - 1);
        if (scopeStack.length > 0 && scopeStack[scopeStack.length - 1].depth === braceDepth) {
          scopeStack.pop();
        }
        pendingCfgActive = null;
        i += 1;
        continue;
      }

      // Recognize `sync_arm!(invoke, "cmd", ...)` / `async_arm!(invoke, "cmd", ...)`
      if (src.startsWith('sync_arm!', i) || src.startsWith('async_arm!', i)) {
        const macroEnd = src.indexOf('!', i);
        let j = macroEnd + 1;
        while (j < src.length && /\s/.test(src[j])) j += 1;
        if (src[j] === '(') {
          const closeParen = findMatchingDelim(src, j, '(', ')', { supportTemplate: false });
          if (closeParen < 0) {
            throw new Error(`Unterminated IPC macro invocation in ${srcInfo.rel}`);
          }
          const macroArgs = src.slice(j + 1, closeParen);
          const armMatch = macroArgs.match(/^\s*invoke\s*,\s*"([^"]+)"/);
          if (armMatch && isScopeActive()) {
            const cmd = armMatch[1];
            if (cmds.has(cmd)) {
              duplicates.push(`${cmd} (${srcInfo.rel})`);
            }
            cmds.add(cmd);
          }
          pendingCfgActive = null;
          i = closeParen + 1;
          continue;
        }
      }

      // End of a statement or match arm resets single-arm #[cfg(...)] attribute
      if (ch === ',' || ch === ';') {
        pendingCfgActive = null;
        i += 1;
        continue;
      }

      i += 1;
    }
  }

  if (duplicates.length > 0) {
    throw new Error(`Duplicate backend IPC commands in edition "${edition}": ${duplicates.join(', ')}`);
  }

  return cmds;
}

/**
 * 对指定分版集合（默认全部 4 版）执行严格双向 IPC 对齐核查：
 * 1. 前后端独立提取，集合必须完全相等（防同数异名、单侧被裁）；
 * 2. 所有分版均须包含必需核心命令（防两侧同步误删核心项）；
 * 3. 启用特性必含对应分版命令（防两侧同步误删分版必需项）；
 * 4. 裁剪特性严禁残留该模块命令或敏感前缀处理器（防 Lite 残留敏感处理器）。
 */
export function verifyIpcParityForEditions({
  feSource,
  beSources,
  editions = EDITIONS,
  requiredCoreCommands = REQUIRED_CORE_COMMANDS,
  featureCommands = FEATURE_COMMAND_TABLE,
  sensitivePatterns = SENSITIVE_FEATURE_PATTERNS,
  rustCfgOpts = {},
}) {
  const results = {};
  const errors = [];

  for (const edition of editions) {
    const featureFlags = resolveEditionFeatures(edition);
    let feCmds;
    let beCmds;
    try {
      feCmds = extractFrontendCommandsByEdition(feSource, edition);
      beCmds = extractBackendCommandsByEdition(beSources, edition, rustCfgOpts);
    } catch (err) {
      errors.push(`[${edition}] ${err instanceof Error ? err.message : String(err)}`);
      continue;
    }

    const editionErrors = [];
    if (feCmds.size === 0 || beCmds.size === 0) {
      editionErrors.push(`empty command set (frontend=${feCmds.size}, backend=${beCmds.size})`);
    }

    const missingInBackend = [...feCmds].filter((c) => !beCmds.has(c)).sort();
    const missingInFrontend = [...beCmds].filter((c) => !feCmds.has(c)).sort();
    if (missingInBackend.length > 0) {
      editionErrors.push(`missing in backend (${missingInBackend.length}): ${missingInBackend.join(', ')}`);
    }
    if (missingInFrontend.length > 0) {
      editionErrors.push(`missing in frontend (${missingInFrontend.length}): ${missingInFrontend.join(', ')}`);
    }

    for (const coreCmd of requiredCoreCommands) {
      if (!feCmds.has(coreCmd) || !beCmds.has(coreCmd)) {
        editionErrors.push(
          `missing required core command "${coreCmd}" (frontend=${feCmds.has(coreCmd)}, backend=${beCmds.has(coreCmd)})`,
        );
      }
    }

    for (const [feat, cmds] of Object.entries(featureCommands)) {
      const enabled = Boolean(featureFlags[feat]);
      if (enabled) {
        for (const cmd of cmds) {
          if (!feCmds.has(cmd) || !beCmds.has(cmd)) {
            editionErrors.push(
              `missing required feature(${feat}) command "${cmd}" (frontend=${feCmds.has(cmd)}, backend=${beCmds.has(cmd)})`,
            );
          }
        }
      } else {
        const forbiddenSet = new Set(cmds);
        const sensitiveRe = sensitivePatterns[feat] || null;
        const leakedFe = [...feCmds].filter((c) => forbiddenSet.has(c) || (sensitiveRe && sensitiveRe.test(c))).sort();
        const leakedBe = [...beCmds].filter((c) => forbiddenSet.has(c) || (sensitiveRe && sensitiveRe.test(c))).sort();
        if (leakedFe.length > 0) {
          editionErrors.push(`disabled feature(${feat}) leaked in frontend (${leakedFe.length}): ${leakedFe.join(', ')}`);
        }
        if (leakedBe.length > 0) {
          editionErrors.push(`disabled feature(${feat}) leaked in backend (${leakedBe.length}): ${leakedBe.join(', ')}`);
        }
      }
    }

    results[edition] = {
      edition,
      frontendCount: feCmds.size,
      backendCount: beCmds.size,
      ok: editionErrors.length === 0,
      errors: editionErrors,
      missingInBackend,
      missingInFrontend,
    };
    for (const msg of editionErrors) {
      errors.push(`[${edition}] ${msg}`);
    }
  }

  return {
    ok: errors.length === 0,
    editions: results,
    errors,
  };
}

function resolveFirst(root, candidates) {
  for (const rel of candidates) {
    const abs = path.join(root, rel);
    if (fs.existsSync(abs)) return { rel, abs };
  }
  return null;
}

function runCli() {
  const root = process.cwd();
  const feFile = resolveFirst(root, ['src/shared/ipc/client.ts', 'src/shared/ipc.ts']);
  const beCoreFile = resolveFirst(root, ['src-tauri/src/ipc.rs', 'src-tauri/src/lib.rs']);
  const beExtFile = resolveFirst(root, ['src-tauri/src/ext/real/ipc.rs']);
  const beFiles = [beCoreFile, beExtFile].filter(Boolean);

  if (!feFile || !beCoreFile) {
    console.error('IPC parity check failed: missing frontend or backend IPC source file');
    process.exit(1);
  }

  const feSource = fs.readFileSync(feFile.abs, 'utf8');
  const beSources = beFiles.map((f) => ({ rel: f.rel, content: fs.readFileSync(f.abs, 'utf8') }));
  const report = verifyIpcParityForEditions({ feSource, beSources });

  if (!report.ok) {
    const beLabel = beFiles.map((f) => f.rel).join(' + ');
    console.error(`IPC parity drift detected (${feFile.rel} vs ${beLabel}):`);
    for (const err of report.errors) {
      console.error(`  - ${err}`);
    }
    process.exit(1);
  }

  const fullStats = report.editions.full;
  const summary = EDITIONS.map((ed) => {
    const info = report.editions[ed];
    return `${ed}=${info.frontendCount}/${info.backendCount}`;
  }).join(', ');
  console.log(`OK: ${fullStats.frontendCount}/${fullStats.backendCount} IPC commands matched (0 drift across 4 editions: ${summary})`);
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  runCli();
}

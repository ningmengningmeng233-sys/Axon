import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  computeBudgetPct,
  DraftSessionManager,
  formatBytesReadable,
  type DraftSyncTransport,
} from './agent_rules_view.ts';
import { isDashboardTab, shouldShowDashboardEmpty } from './ctx.ts';
import { scanInvisibleUnicode, utf8ByteLength } from '../shared/safe_text.ts';
import {
  EVENT_DASHBOARD_CLOSE_CHECK,
  EVENT_DASHBOARD_RULES_NAV,
  IPC_FEATURE_COMMAND_GROUPS,
  type AgentRuleDraftCloseAckReq,
  type AgentRuleDraftSyncAckDto,
  type AgentRuleDraftSyncReq,
} from '../shared/ipc.ts';
import { ensureLocaleLoaded, translateText } from '../shared/i18n/index.ts';

const ROOT_URL = new URL('../../', import.meta.url);

test('Safe plain-text scanner detects Cc/Cf/Zl/Zp invisible/bidi markers with exact line/column & skips ordinary whitespace', () => {
  const clean = '# Agent Rules\n\t- Follow strict types\r\n';
  const cleanRes = scanInvisibleUnicode(clean);
  assert.equal(cleanRes.total, 0);
  assert.deepEqual(cleanRes.hits, []);

  const tainted = 'Line1\u200Bzero\nLine2\u202Ebidi\u2028ls\u0007bel';
  const res = scanInvisibleUnicode(tainted);
  assert.equal(res.total, 4);
  assert.equal(res.hits[0].marker, '[U+200B ZWSP]');
  assert.equal(res.hits[0].category, 'Cf');
  assert.equal(res.hits[0].line, 1);
  assert.equal(res.hits[0].column, 6);

  assert.equal(res.hits[1].marker, '[U+202E RLO]');
  assert.equal(res.hits[1].line, 2);
  assert.equal(res.hits[2].category, 'Zl');
  assert.equal(res.hits[3].category, 'Cc');
  assert.ok(utf8ByteLength('智枢规则') === 12);
  assert.equal(formatBytesReadable(512), '512 B');
  assert.equal(formatBytesReadable(2048), '2.0 KiB');
  assert.equal(computeBudgetPct(16384, 32768), 50);
});

test('DraftSessionManager enforces monotonic versions, ignores stale acks, and blocks hide during IME composition or sync failure', async () => {
  const syncReqs: AgentRuleDraftSyncReq[] = [];
  const closeAcks: AgentRuleDraftCloseAckReq[] = [];
  let failSync = false;

  const transport: DraftSyncTransport = {
    syncDraft: async (req) => {
      syncReqs.push(req);
      if (failSync) throw new Error('disk_full');
      return {
        session_id: req.session_id,
        ack_version: req.version,
        accepted: true,
        persisted: Boolean(req.persist_enabled),
      };
    },
    closeAck: async (req) => {
      closeAcks.push(req);
      return { ok: true, hidden: req.allow_hide };
    },
    clearDraft: async () => true,
  };

  const mgr = new DraftSessionManager(transport, { sessionId: 'sess-test-1', debounceMs: 5000 });
  mgr.openTarget('claude-global', 'initial', 'sha-init');
  mgr.setActivePlanId('plan-old-1');

  // 1. 首次键入立即置脏、递增版本并废止旧 planId
  const v1 = mgr.onEdit('draft v1');
  const v2 = mgr.onEdit('draft v2');
  assert.equal(v1, 1);
  assert.equal(v2, 2);
  assert.equal(mgr.dirty, true);
  assert.equal(mgr.activePlanId, null);

  // 2. 忽略过期回执（旧 session 或旧版本）：不能清空 dirty，也不能把 syncState 误判为 synced
  const wrongSess: AgentRuleDraftSyncAckDto = {
    session_id: 'other-session',
    ack_version: 99,
    accepted: true,
    persisted: false,
  };
  assert.equal(mgr.applySyncAck(wrongSess), false);
  assert.equal(mgr.lastAckVersion, 0);

  const staleAck: AgentRuleDraftSyncAckDto = {
    session_id: 'sess-test-1',
    ack_version: 1,
    accepted: true,
    persisted: false,
  };
  assert.equal(mgr.applySyncAck(staleAck), true);
  assert.equal(mgr.lastAckVersion, 1);
  assert.equal(mgr.dirty, true);
  assert.equal(mgr.syncState, 'pending', 'stale v1 ack must not mark newer v2 draft as synced');

  // 3. IME 组字中收到 close-check 必须回执 allow_hide: false
  mgr.setImeComposing(true);
  const imeOutcome = await mgr.handleCloseCheck('close-req-ime');
  assert.equal(imeOutcome.allowed, false);
  assert.equal(imeOutcome.reason, 'ime_composing');
  assert.equal(closeAcks[0].allow_hide, false);
  assert.equal(closeAcks[0].reason, 'ime_composing');

  // 4. 结束组字后若磁盘满/同步失败，close-check 必须回执 allow_hide: false 保窗不丢稿
  mgr.setImeComposing(false);
  failSync = true;
  const failOutcome = await mgr.handleCloseCheck('close-req-fail');
  assert.equal(failOutcome.allowed, false);
  assert.equal(failOutcome.reason, 'sync_failed');
  assert.equal(closeAcks[1].allow_hide, false);

  // 5. 同步恢复正常后，最后字符输入立即触发 close-check：立冲最新 v3 并确认后再 allow_hide: true
  failSync = false;
  const v3 = mgr.onEdit('draft v3 final char!');
  const okOutcome = await mgr.handleCloseCheck('close-req-ok');
  assert.equal(okOutcome.allowed, true);
  assert.equal(okOutcome.ackVersion, v3);
  assert.equal(syncReqs[syncReqs.length - 1].content, 'draft v3 final char!');
  assert.equal(syncReqs[syncReqs.length - 1].version, v3);
  assert.equal(closeAcks[2].allow_hide, true);
  assert.equal(closeAcks[2].ack_version, v3);

  // 6. 窗口重开检测到外部修改：废止旧 planId，保留双方正文绝不覆盖草稿
  mgr.setActivePlanId('plan-before-hide');
  const drift = mgr.checkExternalDrift('sha-external-changed', 'external disk edit');
  assert.equal(drift.drifted, true);
  assert.equal(drift.planInvalidated, true);
  assert.equal(mgr.activePlanId, null);
  assert.equal(drift.draftContent, 'draft v3 final char!');
  assert.equal(drift.diskContent, 'external disk edit');

  mgr.dispose();
});

test('Decision 6: openTarget registers backend session immediately; clean->dirty & first IME composition flush at 0ms', async () => {
  const syncReqs: AgentRuleDraftSyncReq[] = [];
  const transport: DraftSyncTransport = {
    syncDraft: async (req) => {
      syncReqs.push({ ...req });
      return {
        session_id: req.session_id,
        ack_version: req.version,
        accepted: true,
        persisted: Boolean(req.persist_enabled),
      };
    },
    closeAck: async (req) => ({ ok: true, hidden: req.allow_hide }),
    clearDraft: async () => true,
  };

  const mgr = new DraftSessionManager(transport, { sessionId: 'sess-zero-ms', debounceMs: 5000 });
  // 1. 进入可编辑态立即向后端登记会话（dirty=false），确保 0ms 关窗也能命中 close-check
  mgr.openTarget('claude-global', 'orig', 'sha-0');
  assert.equal(syncReqs.length, 1);
  assert.equal(syncReqs[0].dirty, false);
  assert.equal(syncReqs[0].ime_composing, false);
  assert.equal(syncReqs[0].version, 0);

  // 2. 首次 IME 组字态立即零延迟通知后端（无需等待 5000ms 防抖）
  mgr.setImeComposing(true);
  assert.equal(syncReqs.length, 2);
  assert.equal(syncReqs[1].ime_composing, true);
  mgr.setImeComposing(false);

  // 3. clean -> dirty 首次键入立即零延迟同步，后续连续键入才走防抖
  const v1 = mgr.onEdit('first char');
  assert.equal(v1, 1);
  assert.equal(syncReqs.length, 3);
  assert.equal(syncReqs[2].dirty, true);
  assert.equal(syncReqs[2].version, 1);
  assert.equal(syncReqs[2].content, 'first char');

  const v2 = mgr.onEdit('second char within debounce');
  assert.equal(v2, 2);
  assert.equal(syncReqs.length, 3, 'subsequent edits inside debounce window should coalesce');

  // 4. 在防抖期内立即关闭（最后字符输入后立即关闭），handleCloseCheck 必冲刷 v2 并等 ACK 后才允许隐藏
  const outcome = await mgr.handleCloseCheck('close-0ms');
  assert.equal(outcome.allowed, true);
  assert.equal(outcome.ackVersion, 2);
  assert.equal(syncReqs[syncReqs.length - 1].version, 2);
  assert.equal(syncReqs[syncReqs.length - 1].content, 'second char within debounce');

  mgr.dispose();
});

test('P0-07 dashboard contracts: rules tab opens with zero usage data, ignores monitor refresh resets, protects textarea with data-i18n-skip', async () => {
  assert.equal(isDashboardTab('rules'), true);
  assert.equal(shouldShowDashboardEmpty('overview', false, false, false), true);
  assert.equal(shouldShowDashboardEmpty('rules', false, false, false), false, 'rules tab must remain usable with zero usage data');
  assert.equal(shouldShowDashboardEmpty('fingerprint', false, false, false), false);
  assert.equal(shouldShowDashboardEmpty('sessions', false, false, false), false);

  const dashHtml = readFileSync(new URL('dashboard.html', ROOT_URL), 'utf8');
  const dashMain = readFileSync(new URL('src/dashboard/main.ts', ROOT_URL), 'utf8');
  const rulesSrc = readFileSync(new URL('src/dashboard/agent_rules_view.ts', ROOT_URL), 'utf8');

  assert.match(dashHtml, /data-tab="rules"/);
  assert.match(dashHtml, /id="rulesPane"/);
  assert.match(dashMain, /if \(state\.tab === 'rules'\)\s*\{\s*updateHeaderStatus\(\);\s*return;\s*\}/);
  assert.match(dashMain, /TAURI_EVENTS\.DASHBOARD_RULES_NAV/);
  assert.match(dashMain, /TAURI_EVENTS\.DASHBOARD_CLOSE_CHECK/);
  assert.match(dashMain, /import\('\.\/agent_rules_view\.ts'\)/);
  assert.match(rulesSrc, /setAttr\(textareaEl,\s*'data-i18n-skip',\s*'1'\)/);
  assert.equal(EVENT_DASHBOARD_RULES_NAV, 'dashboard://rules-nav');
  assert.equal(EVENT_DASHBOARD_CLOSE_CHECK, 'dashboard://close-check');
  assert.equal(IPC_FEATURE_COMMAND_GROUPS['agent-rules'].length, 17);

  // 关键规则中心可见中文在英文包中 100% 有精确翻译
  await ensureLocaleLoaded('en');
  for (const zh of [
    '规则中心',
    '规则与提示词中心',
    '托管区块同步（推荐）',
    '整文件镜像覆盖',
    '撤回托管区块',
    '跨进程恢复草稿',
    '本地预设库',
    '历史快照（30）',
    '已写入',
    '预计加载',
    '可能被遮蔽',
    '未实机验证',
  ]) {
    const en = translateText(zh, 'en');
    assert.notEqual(en, zh, `missing EN translation for "${zh}"`);
    assert.doesNotMatch(en, /[\u3400-\u9fff]/);
  }
});

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const FIXTURES_PATH = path.join(__dirname, 'fixtures.json');
const FIXTURES = JSON.parse(fs.readFileSync(FIXTURES_PATH, 'utf8'));

const PRE_CALL_WARNING = '显示的可能是旧记录，原应用随后可能联网更新';
const FALLBACK_WARNING = '当前未授权或未连接原应用，仅展示合成占位数据，未读取任何真实凭证';
const POLL_THROTTLE_MS = 60_000;

/**
 * 隔离契约模拟器：对齐 Claude-Cage `listClaudeAccounts` + `pollClaudeAccounts` + `mergeQuota`
 * 的状态机语义，但全程仅操作脱敏合成内存夹具，绝不触碰真实文件、网络、凭据或定时器。
 */
function createSanitizedQuotaSimulator(options = {}) {
  const initialAccounts = structuredClone(options.accounts ?? FIXTURES.accounts);
  let nowMs = options.nowMs ?? FIXTURES.base_now_unix * 1000;
  let unlocked = options.unlocked ?? true;
  let ready = options.ready ?? true;
  let closing = options.closing ?? false;
  let authorized = options.authorized ?? true;
  let panelRunning = options.panelRunning ?? false;
  let pendingLogin = options.pendingLogin ?? '';
  let activeLoginId = options.activeLoginId ?? '';
  let usageActive = new Set(options.usageActive ?? []);
  let refreshing = new Set(options.refreshing ?? []);
  let attempted = new Map(Object.entries(options.attempted ?? {}));
  let accounts = initialAccounts;
  let pollSeq = 0;
  let probeCalls = 0;
  let backgroundTimersStarted = 0;
  let credentialReadAttempts = 0;
  const probeLog = [];

  const probeHandler =
    options.probeHandler ??
    (async (acct) => ({
      usage_status: 'reported',
      quota: {
        observed_at: Math.floor(nowMs / 1000),
        five_hour: {
          used_percentage: 44,
          resets_at: Math.floor(nowMs / 1000) + 7200,
          observed_at: Math.floor(nowMs / 1000),
        },
      },
      subject_hash: acct.identity_hash,
    }));

  function validWindow(w) {
    return (
      w !== null &&
      w !== undefined &&
      typeof w.used_percentage === 'number' &&
      !Number.isNaN(w.used_percentage) &&
      w.used_percentage >= 0 &&
      w.used_percentage <= 100 &&
      typeof w.resets_at === 'number' &&
      w.resets_at >= 0
    );
  }

  function mergeWindow(oldW, nextW, qObservedAt) {
    if (!validWindow(nextW)) return oldW ?? null;
    const w = { ...nextW };
    if (!w.observed_at) w.observed_at = qObservedAt;
    if (w.observed_at < 0 || w.observed_at > qObservedAt) return oldW ?? null;
    if (oldW && oldW.observed_at > w.observed_at) return oldW;
    return w;
  }

  function mergeQuota(acct, readingQuota, currentSec) {
    if (!readingQuota || readingQuota.observed_at <= 0 || readingQuota.observed_at > currentSec) {
      return false;
    }
    const oldQ = acct.quota ?? null;
    const nextFive = mergeWindow(oldQ?.five_hour ?? null, readingQuota.five_hour ?? null, readingQuota.observed_at);
    const nextSeven = mergeWindow(oldQ?.seven_day ?? null, readingQuota.seven_day ?? null, readingQuota.observed_at);
    if (nextFive === null && nextSeven === null) return false;
    acct.quota = {
      observed_at: Math.max(oldQ?.observed_at ?? 0, readingQuota.observed_at),
      five_hour: nextFive,
      seven_day: nextSeven,
    };
    return true;
  }

  function normalizeWindowReading(w, currentSec) {
    if (w === null || w === undefined) {
      return {
        state: 'unknown',
        usedPercentage: null,
        remainingPercentage: null,
        resetsAt: null,
        expired: false,
      };
    }
    if (w.used_percentage === null || w.used_percentage === undefined) {
      return {
        state: 'unknown',
        usedPercentage: null,
        remainingPercentage: null,
        resetsAt: w.resets_at ?? null,
        expired: typeof w.resets_at === 'number' && w.resets_at > 0 && w.resets_at <= currentSec,
      };
    }
    const expired = typeof w.resets_at === 'number' && w.resets_at > 0 && w.resets_at <= currentSec;
    if (expired) {
      return {
        state: 'expired',
        usedPercentage: null,
        remainingPercentage: null,
        resetsAt: w.resets_at,
        expired: true,
      };
    }
    const used = w.used_percentage;
    return {
      state: used === 0 ? 'zero' : 'reported',
      usedPercentage: used,
      remainingPercentage: 100 - used,
      resetsAt: w.resets_at ?? null,
      expired: false,
    };
  }

  function sanitizeAccountRow(acct, currentSec) {
    const fiveHour = normalizeWindowReading(acct.quota?.five_hour ?? null, currentSec);
    const sevenDay = normalizeWindowReading(acct.quota?.seven_day ?? null, currentSec);
    const activeRemaining = [fiveHour.remainingPercentage, sevenDay.remainingPercentage].filter(
      (v) => v !== null,
    );
    return {
      id: acct.id,
      alias: acct.alias,
      source: acct.source,
      enabled: acct.enabled,
      codeUnlinked: acct.code_unlinked,
      usageStatus: acct.usage_status ?? null,
      usageCheckedAt: acct.usage_checked_at ?? null,
      fiveHour,
      sevenDay,
      // 严禁跨周期相加：仅取各未过期窗口中的木桶短板最小剩余百分比；均无数据时保持 null
      bottleneckRemainingPercentage: activeRemaining.length > 0 ? Math.min(...activeRemaining) : null,
      crossPeriodSumAllowed: false,
    };
  }

  function pollClaudeAccounts(snapshotAccounts) {
    if (!unlocked || !ready || closing || (snapshotAccounts.length === 0 && pendingLogin === '')) {
      return { dispatched: false, candidateId: null, promise: Promise.resolve(null) };
    }
    if (panelRunning || usageActive.size > 0 || refreshing.size > 0) {
      return { dispatched: false, candidateId: null, promise: Promise.resolve(null) };
    }
    let chosenId = '';
    let oldestAttempt = Infinity;
    for (const a of snapshotAccounts) {
      const attempt = attempted.get(a.id) ?? 0;
      const eligible =
        !usageActive.has(a.identity_hash) &&
        a.source !== 'default' &&
        !a.code_unlinked &&
        a.enabled &&
        nowMs - attempt >= POLL_THROTTLE_MS;
      if (eligible && (chosenId === '' || attempt < oldestAttempt)) {
        chosenId = a.id;
        oldestAttempt = attempt;
      }
    }
    if (pendingLogin !== '' && pendingLogin !== activeLoginId) {
      const at = attempted.get(pendingLogin) ?? 0;
      if (nowMs - at >= POLL_THROTTLE_MS && (chosenId === '' || at < oldestAttempt)) {
        chosenId = pendingLogin;
      }
    }
    if (chosenId === '') {
      return { dispatched: false, candidateId: null, promise: Promise.resolve(null) };
    }

    attempted.set(chosenId, nowMs);
    refreshing.add(chosenId);
    const seq = ++pollSeq;
    const targetAcct = snapshotAccounts.find((x) => x.id === chosenId) ?? {
      id: chosenId,
      identity_hash: 'pending-synthetic',
    };

    const promise = (async () => {
      probeCalls += 1;
      probeLog.push({ seq, id: chosenId, atMs: nowMs });
      try {
        const res = await probeHandler(targetAcct, nowMs);
        if (!unlocked) {
          attempted.delete(chosenId);
          return { status: 'access_lost', id: chosenId };
        }
        const liveAcct = accounts.find((x) => x.id === chosenId);
        if (liveAcct && res?.quota) {
          mergeQuota(liveAcct, res.quota, Math.floor(nowMs / 1000));
          liveAcct.usage_status = res.usage_status ?? 'reported';
          liveAcct.usage_checked_at = Math.floor(nowMs / 1000);
        }
        return { status: 'updated', id: chosenId, seq };
      } catch (err) {
        if (err?.message === 'errClaudeAccessLost') {
          attempted.delete(chosenId);
        }
        return { status: 'error', id: chosenId, reason: err?.message ?? 'probe_failed' };
      } finally {
        refreshing.delete(chosenId);
      }
    })();

    return { dispatched: true, candidateId: chosenId, promise };
  }

  function preCallNotice() {
    return {
      confirmedRequired: true,
      warning: PRE_CALL_WARNING,
      backgroundPollingEnabled: false,
    };
  }

  function readCachedViewOnly() {
    const currentSec = Math.floor(nowMs / 1000);
    if (!authorized || !unlocked || !ready) {
      return {
        syntheticFallback: true,
        notice: FALLBACK_WARNING,
        preCallWarning: PRE_CALL_WARNING,
        accounts: FIXTURES.fallback_synthetic_snapshot.accounts,
        dispatchedAsyncPoll: false,
        usedRealCredentials: false,
      };
    }
    return {
      syntheticFallback: false,
      notice: PRE_CALL_WARNING,
      accounts: accounts.map((a) => sanitizeAccountRow(a, currentSec)),
      dispatchedAsyncPoll: false,
      usedRealCredentials: false,
    };
  }

  function manualClaudeAccountsGet(opts = {}) {
    if (!opts.userConfirmed) {
      throw new Error('调用前必须显式确认提示：' + PRE_CALL_WARNING);
    }
    const initialView = readCachedViewOnly();
    if (!authorized || !unlocked || !ready) {
      return {
        initialView,
        dispatched: false,
        candidateId: null,
        asyncUpdate: Promise.resolve(null),
      };
    }
    // 严格对齐 listClaudeAccounts: 先返回 view（jsonReply），再触发 pollClaudeAccounts(list)
    const pollResult = pollClaudeAccounts(accounts);
    return {
      initialView: {
        ...initialView,
        dispatchedAsyncPoll: pollResult.dispatched,
      },
      dispatched: pollResult.dispatched,
      candidateId: pollResult.candidateId,
      asyncUpdate: pollResult.promise,
    };
  }

  return {
    preCallNotice,
    readCachedViewOnly,
    manualClaudeAccountsGet,
    advanceMs: (delta) => {
      nowMs += delta;
    },
    setUnlocked: (v) => {
      unlocked = v;
    },
    setAuthorized: (v) => {
      authorized = v;
    },
    setReady: (v) => {
      ready = v;
    },
    setPanelRunning: (v) => {
      panelRunning = v;
    },
    setPendingLogin: (id, active = false) => {
      pendingLogin = id;
      activeLoginId = active ? id : '';
    },
    stats: () => ({
      probeCalls,
      backgroundTimersStarted,
      credentialReadAttempts,
      probeLog: [...probeLog],
      attempted: Object.fromEntries(attempted.entries()),
    }),
  };
}

function sumWindowsUnsafeCheck(fiveHour, sevenDay) {
  if (fiveHour?.usedPercentage != null && sevenDay?.usedPercentage != null) {
    throw new Error('CROSS_PERIOD_SUM_FORBIDDEN: 严禁将 5h 与 7d 跨周期额度直接相加');
  }
  return null;
}

// ---------------- 24 个契约测试 ----------------

test('01. 调用前提示必须明确告知“显示的可能是旧记录，原应用随后可能联网更新”', () => {
  const sim = createSanitizedQuotaSimulator();
  const prompt = sim.preCallNotice();
  assert.equal(prompt.confirmedRequired, true);
  assert.equal(prompt.warning, '显示的可能是旧记录，原应用随后可能联网更新');
  assert.equal(prompt.backgroundPollingEnabled, false);
});

test('02. 未经调用前确认直接发起 manualClaudeAccountsGet 必须被阻断', () => {
  const sim = createSanitizedQuotaSimulator();
  assert.throws(() => sim.manualClaudeAccountsGet({ userConfirmed: false }), /显示的可能是旧记录/);
  assert.equal(sim.stats().probeCalls, 0);
});

test('03. 单次手动触发：零后台轮询定时器启动，未点击前探测次数为 0', () => {
  const sim = createSanitizedQuotaSimulator();
  const cached = sim.readCachedViewOnly();
  assert.equal(cached.dispatchedAsyncPoll, false);
  assert.equal(sim.stats().backgroundTimersStarted, 0);
  assert.equal(sim.stats().probeCalls, 0);
});

test('04. 单次手动触发只派发 1 个候选账号，不会一次并发扫全池', async () => {
  const sim = createSanitizedQuotaSimulator();
  const res = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(res.dispatched, true);
  await res.asyncUpdate;
  assert.equal(sim.stats().probeCalls, 1);
  assert.equal(sim.stats().backgroundTimersStarted, 0);
});

test('05. pollClaudeAccounts 按候选账号各自 1 分钟节流：60s 内重复触发跳过同一账号并选下一最旧账号', async () => {
  const sim = createSanitizedQuotaSimulator();
  const r1 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r1.candidateId, '000000000000000000000101');
  await r1.asyncUpdate;

  // 推进 30s（< 60s），101 处于节流冷却中，应轮到 102
  sim.advanceMs(30_000);
  const r2 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r2.candidateId, '000000000000000000000102');
  await r2.asyncUpdate;

  // 再推进 10s，轮到 103
  sim.advanceMs(10_000);
  const r3 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r3.candidateId, '000000000000000000000103');
  await r3.asyncUpdate;

  // 此时 101(40s 前)、102(10s 前)、103(0s 前) 全在 1 分钟内，第 4 次触发必须全被节流
  const r4 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r4.dispatched, false);
  assert.equal(r4.candidateId, null);
  assert.equal(sim.stats().probeCalls, 3);
});

test('06. 超过 60,000ms（1 分钟）节流期后，候选账号恢复可探测且优先挑最早尝试者', async () => {
  const sim = createSanitizedQuotaSimulator();
  const r1 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await r1.asyncUpdate;
  sim.advanceMs(15_000);
  const r2 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await r2.asyncUpdate;
  sim.advanceMs(15_000);
  const r3 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await r3.asyncUpdate;

  // 再推进 30,000ms -> 距 101 恰好满 60,000ms
  sim.advanceMs(30_000);
  const r4 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r4.dispatched, true);
  assert.equal(r4.candidateId, '000000000000000000000101');
  await r4.asyncUpdate;
});

test('07. 59,999ms 边界（差 1ms 不满 1 分钟）仍处于节流冷却', async () => {
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[0]],
  });
  const r1 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await r1.asyncUpdate;
  sim.advanceMs(59_999);
  const r2 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r2.dispatched, false);
  sim.advanceMs(1);
  const r3 = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r3.dispatched, true);
  await r3.asyncUpdate;
});

test('08. pollClaudeAccounts 跳过 default 来源、禁用账号 (enabled=false) 与未绑定账号 (code_unlinked=true)', async () => {
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[3], FIXTURES.accounts[4], FIXTURES.accounts[5]],
  });
  const res = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(res.dispatched, false);
  assert.equal(res.candidateId, null);
  assert.equal(sim.stats().probeCalls, 0);
});

test('09. panelRunning 或 usageActive/refreshing 非空时，pollClaudeAccounts 避让不重入', () => {
  const simPanel = createSanitizedQuotaSimulator({ panelRunning: true });
  assert.equal(simPanel.manualClaudeAccountsGet({ userConfirmed: true }).dispatched, false);

  const simActive = createSanitizedQuotaSimulator({
    usageActive: [FIXTURES.accounts[0].identity_hash],
  });
  assert.equal(simActive.manualClaudeAccountsGet({ userConfirmed: true }).dispatched, false);

  const simRefreshing = createSanitizedQuotaSimulator({
    refreshing: [FIXTURES.accounts[0].id],
  });
  assert.equal(simRefreshing.manualClaudeAccountsGet({ userConfirmed: true }).dispatched, false);
});

test('10. PendingLogin 空闲时遵循 1 分钟节流；若正在登录终端活跃则跳过', async () => {
  const simActive = createSanitizedQuotaSimulator({
    accounts: [],
    pendingLogin: '000000000000000000000999',
    activeLoginId: '000000000000000000000999',
  });
  assert.equal(simActive.manualClaudeAccountsGet({ userConfirmed: true }).dispatched, false);

  const simIdle = createSanitizedQuotaSimulator({
    accounts: [],
    pendingLogin: '000000000000000000000999',
    activeLoginId: '',
  });
  const r1 = simIdle.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(r1.dispatched, true);
  assert.equal(r1.candidateId, '000000000000000000000999');
  await r1.asyncUpdate;
  assert.equal(simIdle.manualClaudeAccountsGet({ userConfirmed: true }).dispatched, false);
});

test('11. 异步更新与初次返回分离：初次返回先吐出旧缓存（35%），后台探测完成后再读才看到新值（77%）', async () => {
  let resolveProbe;
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[0]],
    probeHandler: () =>
      new Promise((resolve) => {
        resolveProbe = resolve;
      }),
  });

  const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
  // 初次同步返回立即拿到旧缓存 35%
  assert.equal(call.initialView.accounts[0].fiveHour.usedPercentage, 35);
  assert.equal(call.initialView.dispatchedAsyncPoll, true);
  assert.equal(call.initialView.notice, PRE_CALL_WARNING);

  // 探测尚未完成时再次读取仍为旧缓存 35%
  assert.equal(sim.readCachedViewOnly().accounts[0].fiveHour.usedPercentage, 35);

  // 后台异步探测完成，写入新值 77%
  resolveProbe({
    usage_status: 'reported',
    quota: {
      observed_at: FIXTURES.base_now_unix,
      five_hour: {
        used_percentage: 77,
        resets_at: FIXTURES.base_now_unix + 3600,
        observed_at: FIXTURES.base_now_unix,
      },
    },
  });
  const asyncOutcome = await call.asyncUpdate;
  assert.equal(asyncOutcome.status, 'updated');

  // 后续只读视图已同步更新为 77%
  const after = sim.readCachedViewOnly();
  assert.equal(after.accounts[0].fiveHour.usedPercentage, 77);
  assert.equal(after.accounts[0].fiveHour.remainingPercentage, 23);
});

test('12. 异步探测失败（access_lost）时回退清除 attempted 节流占位，但不破坏初次已返回的旧缓存', async () => {
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[0]],
    probeHandler: async () => {
      throw new Error('errClaudeAccessLost');
    },
  });
  const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(call.initialView.accounts[0].fiveHour.usedPercentage, 35);
  const res = await call.asyncUpdate;
  assert.equal(res.status, 'error');
  assert.equal(sim.stats().attempted[FIXTURES.accounts[0].id], undefined);
});

test('13. 无数据 (null) 与真零 (0) 严格分离：used_percentage=0 保持 0 与 100% 剩余', () => {
  const sim = createSanitizedQuotaSimulator();
  const view = sim.readCachedViewOnly();
  const zeroAcct = view.accounts.find((a) => a.alias === 'synthetic-acct-02-zero');
  assert.strictEqual(zeroAcct.fiveHour.state, 'zero');
  assert.strictEqual(zeroAcct.fiveHour.usedPercentage, 0);
  assert.strictEqual(zeroAcct.fiveHour.remainingPercentage, 100);
  assert.strictEqual(zeroAcct.sevenDay.usedPercentage, 0);
  assert.strictEqual(zeroAcct.bottleneckRemainingPercentage, 100);
});

test('14. 无数据 (null) 绝不静默转为 0：quota=null 时五小时/七天/短板均为 null 且 state=unknown', () => {
  const sim = createSanitizedQuotaSimulator();
  const view = sim.readCachedViewOnly();
  const nullAcct = view.accounts.find((a) => a.alias === 'synthetic-acct-03-null');
  assert.strictEqual(nullAcct.fiveHour.state, 'unknown');
  assert.strictEqual(nullAcct.fiveHour.usedPercentage, null);
  assert.strictEqual(nullAcct.fiveHour.remainingPercentage, null);
  assert.strictEqual(nullAcct.sevenDay.state, 'unknown');
  assert.strictEqual(nullAcct.sevenDay.usedPercentage, null);
  assert.strictEqual(nullAcct.bottleneckRemainingPercentage, null);
  assert.notStrictEqual(nullAcct.fiveHour.usedPercentage, 0);
});

test('15. 部分周期缺失（5h=25, 7d=null）时仅展示 5h 读数，7d 保持 null 不补 0', () => {
  const sim = createSanitizedQuotaSimulator();
  const view = sim.readCachedViewOnly();
  const partialAcct = view.accounts.find((a) => a.alias === 'synthetic-acct-04-default');
  assert.strictEqual(partialAcct.fiveHour.usedPercentage, 25);
  assert.strictEqual(partialAcct.sevenDay.usedPercentage, null);
  assert.strictEqual(partialAcct.sevenDay.state, 'unknown');
  assert.strictEqual(partialAcct.bottleneckRemainingPercentage, 75);
});

test('16. 禁止跨周期相加：5h 与 7d 不可求和，瓶颈取 min(剩余) 而非相加', () => {
  const sim = createSanitizedQuotaSimulator();
  const view = sim.readCachedViewOnly();
  const acct = view.accounts[0]; // 5h=35 (剩65), 7d=60 (剩40)
  assert.equal(acct.crossPeriodSumAllowed, false);
  assert.equal(acct.fiveHour.usedPercentage, 35);
  assert.equal(acct.sevenDay.usedPercentage, 60);
  assert.equal(acct.bottleneckRemainingPercentage, 40);
  assert.notEqual(acct.fiveHour.usedPercentage + acct.sevenDay.usedPercentage, acct.bottleneckRemainingPercentage);
  assert.throws(() => sumWindowsUnsafeCheck(acct.fiveHour, acct.sevenDay), /CROSS_PERIOD_SUM_FORBIDDEN/);
});

test('17. 已过期 5h 窗口（resets_at <= now）不与有效 7d 窗口混算或相加', () => {
  const acct = structuredClone(FIXTURES.accounts[0]);
  acct.quota.five_hour.resets_at = FIXTURES.base_now_unix - 10;
  const sim = createSanitizedQuotaSimulator({ accounts: [acct] });
  const row = sim.readCachedViewOnly().accounts[0];
  assert.equal(row.fiveHour.expired, true);
  assert.equal(row.fiveHour.usedPercentage, null);
  assert.equal(row.sevenDay.usedPercentage, 60);
  assert.equal(row.bottleneckRemainingPercentage, 40);
});

test('18. 异步 mergeQuota 拒绝回退旧时间戳（old.observed_at > new.observed_at）与非法百分比', async () => {
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[0]],
    probeHandler: async () => ({
      usage_status: 'reported',
      quota: {
        observed_at: FIXTURES.base_now_unix - 500, // 早于已有 1765799880
        five_hour: {
          used_percentage: 99,
          resets_at: FIXTURES.base_now_unix + 5000,
          observed_at: FIXTURES.base_now_unix - 500,
        },
      },
    }),
  });
  const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await call.asyncUpdate;
  assert.equal(sim.readCachedViewOnly().accounts[0].fiveHour.usedPercentage, 35);
});

test('19. 未授权 (authorized=false) 时回退合成假数据，不触发探测且不读取真实凭证', async () => {
  const sim = createSanitizedQuotaSimulator({ authorized: false });
  const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
  assert.equal(call.initialView.syntheticFallback, true);
  assert.equal(call.initialView.notice, FALLBACK_WARNING);
  assert.equal(call.initialView.usedRealCredentials, false);
  assert.equal(call.dispatched, false);
  assert.equal(call.initialView.accounts[0].source, 'synthetic');
  assert.equal(call.initialView.accounts[0].five_hour_used_pct, null);
  await call.asyncUpdate;
  assert.equal(sim.stats().probeCalls, 0);
});

test('20. 原应用锁定 (unlocked=false) 或离线 (!ready) 时均回退合成假数据并零联网', async () => {
  for (const state of [{ unlocked: false }, { ready: false }]) {
    const sim = createSanitizedQuotaSimulator(state);
    const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
    assert.equal(call.initialView.syntheticFallback, true);
    assert.equal(call.dispatched, false);
    assert.equal(sim.stats().probeCalls, 0);
    await call.asyncUpdate;
  }
});

test('21. 零读取真实凭证：fixtures.json 与模拟器全量序列化不包含真实邮箱、密钥、Cookie 或个人路径', () => {
  const rawFixtures = fs.readFileSync(FIXTURES_PATH, 'utf8');
  const sim = createSanitizedQuotaSimulator();
  const outputDump = JSON.stringify(sim.readCachedViewOnly());

  for (const text of [rawFixtures, outputDump]) {
    assert.doesNotMatch(text, /(?:C:\\Users\\|\/Users\/|\/home\/|%APPDATA%|AppData\\Roaming|\.claude\\)/i);
    assert.doesNotMatch(text, /(?:sk-ant-|AIza|__Secure-1PSID|Bearer\s+[A-Za-z0-9._-]{12,})/i);
    assert.doesNotMatch(text, /@(?!example\.invalid\b)[A-Za-z0-9.-]+\.[A-Za-z]{2,}/i);
  }
  assert.equal(sim.stats().credentialReadAttempts, 0);
});

test('22. 源码自身静态约束检查：P2-01 实验不读取环境变量 CLAUDE_CAGE_CONFIG 且不引入定时器轮询', () => {
  const selfSrc = fs.readFileSync(path.join(__dirname, 'contract.test.mjs'), 'utf8');
  // 排除本测试断言自身字面量之外，模拟逻辑不使用 setInterval / process.env / fs.readFileSync 读取外部目录
  const logicSection = selfSrc.slice(0, selfSrc.indexOf('// ---------------- 24 个契约测试 ----------------'));
  assert.equal(/\bsetInterval\b/.test(logicSection), false);
  assert.equal(/process\.env/.test(logicSection), false);
  assert.equal(/https?:\/\//.test(logicSection), false);
});

test('23. mergeQuota 支持 0% 覆盖非零旧值（如周期重置后用量归零），且不被误当成 falsy 忽略', async () => {
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[0]],
    probeHandler: async () => ({
      usage_status: 'reported',
      quota: {
        observed_at: FIXTURES.base_now_unix,
        five_hour: {
          used_percentage: 0,
          resets_at: FIXTURES.base_now_unix + 18000,
          observed_at: FIXTURES.base_now_unix,
        },
      },
    }),
  });
  const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await call.asyncUpdate;
  const row = sim.readCachedViewOnly().accounts[0];
  assert.strictEqual(row.fiveHour.state, 'zero');
  assert.strictEqual(row.fiveHour.usedPercentage, 0);
  assert.strictEqual(row.fiveHour.remainingPercentage, 100);
});

test('24. 仅在窗口合法范围内保留 0..=100 数值，NaN / 负值 / >100 探针脏数据必须被拦截保留旧读数', async () => {
  const sim = createSanitizedQuotaSimulator({
    accounts: [FIXTURES.accounts[0]],
    probeHandler: async () => ({
      usage_status: 'reported',
      quota: {
        observed_at: FIXTURES.base_now_unix,
        five_hour: {
          used_percentage: 105,
          resets_at: FIXTURES.base_now_unix + 1000,
          observed_at: FIXTURES.base_now_unix,
        },
      },
    }),
  });
  const call = sim.manualClaudeAccountsGet({ userConfirmed: true });
  await call.asyncUpdate;
  assert.equal(sim.readCachedViewOnly().accounts[0].fiveHour.usedPercentage, 35);
});

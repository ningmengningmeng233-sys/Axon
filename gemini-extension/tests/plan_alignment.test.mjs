// From the project root, run: node --test gemini-extension/tests/plan_alignment.test.mjs
// C6–C17 alignment, ambiguity & scheduling decoupling suite (migrated from chatgpt_handoff_v2).
import test from "node:test";
import assert from "node:assert/strict";
import { BOUND_PLAN_SITES_KEY as key, initPlanRadarSync } from "../src/plan_sync.js";

const a = "https://alpha.example.org",
  b = "https://beta.example.org";
const shared = "webplan-shared";
const make = (origin, label = "old") => ({
  origin,
  consoleUrl: origin + "/console",
  id: shared,
  label,
  adapterHint: "newapi",
});

function latch() {
  let signal, release;
  const ready = new Promise((r) => {
    signal = r;
  });
  const done = new Promise((r) => {
    release = r;
  });
  return {
    ready,
    release,
    wait: async () => {
      signal();
      await done;
    },
  };
}

async function setup(initial = [], stop = "") {
  const s = {
    rows: structuredClone(initial),
    writeCount: 0,
    permitted: true,
    rejectWrite: false,
    failAlarm: false,
    created: 0,
    scheduled: false,
    pushes: 0,
    collections: 0,
  };
  const gate = latch();
  const ext = {
    storage: {
      local: {
        async get() {
          return { [key]: structuredClone(s.rows) };
        },
        async set(obj) {
          s.writeCount++;
          if (s.rejectWrite) throw new Error("fixture storage error");
          s.rows = structuredClone(obj[key]);
        },
      },
    },
    permissions: {
      async contains() {
        return s.permitted;
      },
    },
    tabs: {
      async query() {
        return [{ id: 42, url: a + "/console", active: true, title: "fixture" }];
      },
    },
    runtime: { id: "fixture" },
    alarms: {
      async get() {
        return s.scheduled ? { periodInMinutes: 5 } : undefined;
      },
      create() {
        s.created++;
        if (s.failAlarm) throw new Error("fixture create error");
        s.scheduled = true;
      },
      async clear() {
        s.scheduled = false;
        return true;
      },
    },
  };
  const c = initPlanRadarSync(ext, {
    now: () => 1710000000000,
    async executeCollector() {
      s.collections++;
      if (stop === "collect") await gate.wait();
      return {
        kind: "newapi_json",
        statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "first" } },
        selfJson: { success: true, data: { quota: 25000000, used_quota: 25000000, group: "demo" } },
        url: a + "/console",
        title: "first",
      };
    },
    async pushPlanQuota(p) {
      s.pushes++;
      if (stop === "ack") await gate.wait();
      return { provider_id: p.provider_id, updated_at_ms: 1710000000000 };
    },
  });
  await c.reschedule().catch(() => {}); // drain the startup alignment, including the broken-row fixture
  return {
    c,
    s,
    gate,
    ext,
    sync: (k = a) => c.syncBoundSiteByOrigin(k, { force: true, reason: "manual" }),
  };
}

const check = (title, body) => test(title, { timeout: 4500 }, body);

check("C6 混有损坏行时普通解绑禁止悄悄覆盖，修复应走独立入口", async () => {
  const original = [make(a), null, make(b)];
  const { c, s } = await setup(original);
  await assert.rejects(c.unbindSite(a));
  assert.equal(s.writeCount, 0);
  assert.deepEqual(s.rows, original);
});

check("C7 两个来源共用同一 ID，按歧义 ID 解绑必须拒绝且保留两站", async () => {
  const original = [make(a), make(b)];
  const { c, s } = await setup(original);
  const res = await c.unbindSite(shared).catch(() => ({ ok: false }));
  assert.equal(s.rows.length, 2, "ambiguous ID must not remove either origin");
  assert.deepEqual(s.rows, original);
  assert.ok(res?.ok === false || res?.removed === null);
  const ok = await c.unbindSite(a);
  assert.equal(ok.removed.origin, a);
  assert.deepEqual(
    s.rows.map((r) => r.origin),
    [b]
  );
});

check("C8 两个来源共用同一 ID，按歧义 ID 同步必须在采集前停下", async () => {
  const { s, sync } = await setup([make(a), make(b)]);
  const res = await sync(shared).catch(() => ({ ok: false }));
  assert.equal(s.collections, 0, "ambiguous ID must not select the first site");
  assert.equal(s.pushes, 0);
  assert.ok(res?.ok === false || res?.skipped === true);
});

check("C9 闹钟创建同步抛错，禁止绑定落盘后仅给出整体失败", async () => {
  const { c, s } = await setup();
  s.failAlarm = true;
  const [out] = await Promise.allSettled([c.bindSite(make(a))]);
  if (out.status === "rejected") {
    assert.equal(s.rows.length, 0, "rejected bind left a committed row");
    return;
  }
  assert.equal(s.rows.length, 1);
  assert.equal(out.value?.site?.origin, a);
  assert.equal(out.value?.schedulePending, true, "report pending schedule for committed binding");
  s.failAlarm = false;
  await c.reschedule();
  assert.equal(s.scheduled, true);
});

check("C10 已投递后解绑再重绑，旧 ACK 不能改新绑定", async () => {
  const { c, s, gate, sync } = await setup([make(a)], "ack");
  const work = sync();
  await gate.ready;
  await c.unbindSite(a);
  await c.bindSite(make(a, "new"));
  gate.release();
  await work;
  assert.equal(s.pushes, 1);
  assert.equal(s.rows.length, 1);
  assert.equal(s.rows[0].label, "new");
  assert.equal(s.rows[0].lastSyncedAt, null);
});

check("C11 采集期间权限失效，派发前必须重查", async () => {
  const { s, gate, sync } = await setup([make(a)], "collect");
  const work = sync();
  await gate.ready;
  s.permitted = false;
  gate.release();
  await work;
  assert.equal(s.collections, 1);
  assert.equal(s.pushes, 0);
});

check("C12 存储写入临时失败后，后续正常操作仍可执行", async () => {
  const { c, s } = await setup([make(a)]);
  s.rejectWrite = true;
  await assert.rejects(c.bindSite(make(b)));
  s.rejectWrite = false;
  assert.deepEqual(
    s.rows.map((r) => r.origin),
    [a]
  );
  await c.bindSite(make(b));
  assert.deepEqual(s.rows.map((r) => r.origin).sort(), [a, b]);
});

check("C13 已存在正确周期的闹钟，重复调度不能重建", async () => {
  const { s, c } = await setup([make(a)]);
  assert.equal(s.created, 1);
  await c.reschedule();
  await c.reschedule();
  assert.equal(s.created, 1);
});

check("C14 创建闹钟异步失败，状态必须显示待恢复", async () => {
  const { s, c, ext } = await setup();
  ext.alarms.create = () => Promise.reject(new Error("fixture async create error"));
  const response = await c.bindSite(make(a));
  assert.equal(s.rows.length, 1);
  assert.equal(response.schedulePending, true);
});

check("C15 读取现存闹钟失败，不能无条件创建", async () => {
  const { s, c, ext } = await setup();
  ext.alarms.get = async () => {
    throw new Error("fixture alarm read error");
  };
  const response = await c.bindSite(make(a));
  assert.equal(s.created, 0);
  assert.equal(response.schedulePending, true);
});

check("C16 清理闹钟异常，已解绑的记录保持删除并报告待恢复", async () => {
  const { s, c, ext } = await setup([make(a)]);
  ext.alarms.clear = async () => {
    throw new Error("fixture alarm clear error");
  };
  const response = await c.unbindSite(a);
  assert.equal(s.rows.length, 0);
  assert.equal(response.schedulePending, true);
});

check("C17 缺少存储写入能力时不能假报成功", async () => {
  const { s, c, ext } = await setup();
  delete ext.storage.local.set;
  await assert.rejects(c.bindSite(make(a)));
  assert.equal(s.rows.length, 0);
  assert.equal(s.created, 0);
});

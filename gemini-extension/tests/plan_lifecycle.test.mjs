// From the project root, run: node --test gemini-extension/tests/plan_lifecycle.test.mjs
// C0–C5 concurrency & lifecycle regression suite (migrated from chatgpt_handoff_v2).
// Tests import the project's public controller, use memory storage and no real browser or host.
import test from "node:test";
import assert from "node:assert/strict";
import { initPlanRadarSync } from "../src/plan_sync.js";

const origin = "https://alpha.example.org";
const other = "https://beta.example.org";
const site = (url = origin, label = "first") => ({
  origin: url,
  consoleUrl: url + "/console",
  label,
  adapterHint: "newapi",
});
const waitPoint = () => {
  let enter, release;
  const started = new Promise((r) => {
    enter = r;
  });
  const done = new Promise((r) => {
    release = r;
  });
  return {
    started,
    release,
    pause: async () => {
      enter();
      await done;
    },
  };
};

async function setup(pauseAt = "") {
  let data = {},
    fault = false;
  const gate = waitPoint(),
    pushes = [];
  const ext = {
    storage: {
      local: {
        async get() {
          if (fault) throw Error("test read failure");
          return structuredClone(data);
        },
        async set(obj) {
          data = { ...data, ...structuredClone(obj) };
        },
      },
    },
    permissions: {
      async contains() {
        if (pauseAt === "permission") {
          await gate.pause();
          return false;
        }
        return true;
      },
    },
    tabs: {
      async query() {
        return [{ id: 7, active: true, url: origin + "/console", title: "test" }];
      },
    },
    runtime: { id: "fixture" },
    alarms: {
      async get() {
        return undefined;
      },
      create() {},
      async clear() {
        return true;
      },
    },
  };
  const radar = initPlanRadarSync(ext, {
    now: () => 1710000000000,
    async executeCollector() {
      if (pauseAt === "collect") await gate.pause();
      return {
        kind: "newapi_json",
        statusJson: { success: true, data: { quota_per_unit: 500000, system_name: "first" } },
        selfJson: { success: true, data: { quota: 25000000, used_quota: 25000000, group: "demo" } },
        url: origin + "/console",
        title: "first",
      };
    },
    async pushPlanQuota(p) {
      pushes.push(p);
      return { provider_id: p.provider_id, updated_at_ms: 1710000000000 };
    },
  });
  await radar.reschedule();
  const list = async () => await radar.listBoundSites();
  const sync = () => radar.syncBoundSiteByOrigin(origin, { force: true, reason: "manual" });
  return {
    radar,
    gate,
    pushes,
    list,
    sync,
    failReads: (b) => {
      fault = b;
    },
  };
}

const run = (title, fn) => test(title, { timeout: 4500 }, fn);

run("C0 正常绑定可发出一次推送", async () => {
  const f = await setup();
  await f.radar.bindSite(site());
  const result = await f.sync();
  assert.equal(result.ok, true);
  assert.equal(f.pushes.length, 1);
  assert.equal((await f.list()).length, 1);
});

run("C1 采集期间完成解绑，迟到结果不得推送", async () => {
  const f = await setup("collect");
  await f.radar.bindSite(site());
  const work = f.sync();
  await f.gate.started;
  await f.radar.unbindSite(origin);
  f.gate.release();
  await work;
  assert.equal((await f.list()).length, 0);
  assert.equal(f.pushes.length, 0);
});

run("C2 权限检查期间完成解绑，旧权限结果不得恢复绑定", async () => {
  const f = await setup("permission");
  await f.radar.bindSite(site());
  const work = f.sync();
  await f.gate.started;
  await f.radar.unbindSite(origin);
  f.gate.release();
  await work;
  assert.equal((await f.list()).length, 0);
});

run("C3 同站解绑后重绑，旧任务不得改写新绑定", async () => {
  const f = await setup("collect");
  await f.radar.bindSite(site());
  const work = f.sync();
  await f.gate.started;
  await f.radar.unbindSite(origin);
  await f.radar.bindSite(site(origin, "replacement"));
  f.gate.release();
  await work;
  const entries = await f.list();
  assert.equal(entries.length, 1);
  assert.equal(entries[0].label, "replacement");
  assert.equal(f.pushes.length, 0);
});

run("C4 两站并发绑定，两个成功返回的结果都应保留", async () => {
  const f = await setup();
  await Promise.all([f.radar.bindSite(site()), f.radar.bindSite(site(other, "second"))]);
  assert.deepEqual(
    (await f.list()).map((x) => x.origin).sort(),
    [origin, other].sort()
  );
});

run("C5 读存储失败时新增站点不能覆盖已有绑定", async () => {
  const f = await setup();
  await f.radar.bindSite(site());
  f.failReads(true);
  try {
    await f.radar.bindSite(site(other, "second"));
  } catch {}
  finally {
    f.failReads(false);
  }
  assert.ok(
    (await f.list()).some((s) => s.origin === origin),
    "existing binding lost"
  );
});

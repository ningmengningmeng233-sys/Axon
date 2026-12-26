// Copyright (c) 2026 Sword-New-New (MIT License) — Adapted for 智枢 (LingoHub)
// Serialize mutations for the ONE background controller that owns bound_plan_sites.
// A ticket only identifies an in-flight task in this worker. It is not desktop authorization.

function computeRawDigest(value) {
  let h1 = 0x811c9dc5;
  let h2 = 0x01000193;
  const feed = (str) => {
    for (let i = 0; i < str.length; i++) {
      const c = str.charCodeAt(i);
      h1 = Math.imul(h1 ^ c, 0x01000193) >>> 0;
      h2 = Math.imul(h2 ^ ((c + i) & 0xffff), 0x85ebca6b) >>> 0;
    }
  };
  const walk = (v, depth) => {
    if (depth > 8) {
      feed("#D");
      return;
    }
    if (v === null) {
      feed("N");
      return;
    }
    if (v === undefined) {
      feed("U");
      return;
    }
    const t = typeof v;
    if (t === "string") {
      feed(`S${v.length}:${v}`);
      return;
    }
    if (t === "number" || t === "boolean" || t === "bigint") {
      feed(`${t[0]}:${String(v)}`);
      return;
    }
    if (Array.isArray(v)) {
      feed(`A${v.length}[`);
      for (let i = 0; i < v.length; i++) {
        walk(v[i], depth + 1);
        feed(",");
      }
      feed("]");
      return;
    }
    if (t === "object") {
      const keys = Object.keys(v).sort();
      feed(`O${keys.length}{`);
      for (const k of keys) {
        feed(`K${k.length}:${k}=`);
        walk(v[k], depth + 1);
        feed(";");
      }
      feed("}");
      return;
    }
    feed(`X:${t}`);
  };
  walk(value, 0);
  return `${h1.toString(16).padStart(8, "0")}${h2.toString(16).padStart(8, "0")}`;
}

function makeStoreError(message, code) {
  return Object.assign(new Error(message), { code });
}

export function createPlanBindingStore({ load, save, normalize, upsert, remove, cleanSite, alignAlarm }) {
  let tail = Promise.resolve();
  let epoch = 0;
  const tickets = new Map();

  const serial = (action) => {
    const job = tail.then(action);
    tail = job.then(() => undefined, () => undefined);
    return job;
  };

  const inspectRaw = (raw) => {
    const version = `r${epoch}-${computeRawDigest(raw)}`;
    if (raw === undefined) {
      return {
        version,
        validSites: [],
        droppedCount: 0,
        duplicateCount: 0,
        corrupted: false,
      };
    }
    if (!Array.isArray(raw)) {
      return {
        version,
        validSites: [],
        droppedCount: 1,
        duplicateCount: 0,
        corrupted: true,
      };
    }
    const dedupedValid = [];
    const seenOrigins = new Set();
    let droppedCount = 0;
    let duplicateCount = 0;
    for (const item of raw) {
      const clean = cleanSite(item);
      if (!clean) {
        droppedCount += 1;
        continue;
      }
      if (seenOrigins.has(clean.origin)) {
        duplicateCount += 1;
        continue;
      }
      seenOrigins.add(clean.origin);
      dedupedValid.push(clean);
    }
    const validSites = normalize(dedupedValid);
    if (dedupedValid.length > validSites.length) {
      droppedCount += dedupedValid.length - validSites.length;
    }
    const corrupted = droppedCount > 0 || duplicateCount > 0 || validSites.length !== raw.length;
    return {
      version,
      validSites,
      droppedCount,
      duplicateCount,
      corrupted,
    };
  };

  const read = async () => {
    const raw = await load();
    if (raw === undefined) return [];
    if (!Array.isArray(raw)) {
      throw makeStoreError("站点绑定记录不可读，已停止修改，请使用修复入口恢复", "corrupted_store");
    }
    const rows = normalize(raw);
    if (rows.length !== raw.length) {
      throw makeStoreError("站点绑定记录存在损坏或重复条目，已停止修改，请使用修复入口恢复", "corrupted_store");
    }
    return rows;
  };

  const persist = async (next) => {
    const safe = normalize(next);
    if (next.length !== safe.length) {
      throw makeStoreError("站点绑定记录校验失败", "invalid_store_payload");
    }
    await save(safe);
    return safe;
  };

  const find = (rows, origin) => rows.find((s) => s.origin === origin);
  const isCurrent = (site, ticket) => Boolean(site && ticket && tickets.get(site.origin) === ticket);

  const rejectAmbiguous = () => {
    throw makeStoreError("多个站点使用同一标识，请从站点列表选择", "ambiguous_site");
  };

  // The binding is committed. A scheduler failure must not trigger permission rollback.
  const scheduleAfterCommit = async (sites) => {
    try {
      await alignAlarm(sites);
      return { schedulePending: false };
    } catch {
      return { schedulePending: true };
    }
  };

  const open = (match) =>
    serial(async () => {
      const sites = await read();
      const matches = sites.filter(match);
      if (matches.length > 1) rejectAmbiguous();
      const [site] = matches;
      if (!site) return { sites };
      if (!tickets.has(site.origin)) tickets.set(site.origin, Symbol());
      return { sites, site, ticket: tickets.get(site.origin) };
    });

  const bind = (raw) =>
    serial(async () => {
      const item = cleanSite(raw);
      if (!item) throw makeStoreError("无效的控制台网址", "invalid_site");
      const saved = await persist(upsert(await read(), raw));
      epoch += 1;
      tickets.set(item.origin, Symbol());
      return { sites: saved, site: find(saved, item.origin), ...(await scheduleAfterCommit(saved)) };
    });

  const unbind = (key) =>
    serial(async () => {
      const before = await read();
      const next = remove(before, key);
      if (before.length - next.length > 1) rejectAmbiguous();
      const sites = await persist(next);
      const removed = before.filter((s) => !find(sites, s.origin));
      if (removed.length > 0) epoch += 1;
      for (const item of removed) tickets.delete(item.origin);
      return { sites, removed: removed[0] ?? null, ...(await scheduleAfterCommit(sites)) };
    });

  const revokeMatches = (predicate) =>
    serial(async () => {
      const before = await read();
      const removed = before.filter(predicate);
      if (removed.length === 0) {
        return { sites: before, removed: [], schedulePending: false };
      }
      const removedOrigins = new Set(removed.map((s) => s.origin));
      const next = before.filter((s) => !removedOrigins.has(s.origin));
      const sites = await persist(next);
      epoch += 1;
      for (const item of removed) tickets.delete(item.origin);
      return { sites, removed, ...(await scheduleAfterCommit(sites)) };
    });

  const update = (site, ticket, fields) =>
    serial(async () => {
      const sites = await read();
      const prev = find(sites, site.origin);
      if (!prev || !isCurrent(site, ticket)) return { sites, stale: true };
      const item = cleanSite({ ...prev, ...fields });
      if (!item || item.origin !== site.origin) {
        throw makeStoreError("站点已变化，请重新确认", "site_changed");
      }
      const saved = await persist(upsert(sites, item));
      return { sites: saved, site: find(saved, site.origin) };
    });

  const previewRepair = () =>
    serial(async () => {
      const raw = await load();
      // Only return sanitized entries and aggregate counts — never expose raw corrupted rows.
      return inspectRaw(raw);
    });

  const applyRepair = ({ version, mode } = {}) =>
    serial(async () => {
      if (mode !== "keep_valid" && mode !== "reset_all") {
        throw makeStoreError("不支持的修复模式", "invalid_repair_mode");
      }
      const raw = await load();
      const current = inspectRaw(raw);
      if (typeof version !== "string" || !version || version !== current.version) {
        throw makeStoreError("绑定记录已变化，请重新预览后再修复", "repair_stale");
      }
      const next = mode === "reset_all" ? [] : current.validSites;
      const saved = await persist(next);
      epoch += 1;
      // Invalidate all prior in-flight task tickets after repair.
      tickets.clear();
      return {
        sites: saved,
        mode,
        droppedCount: current.droppedCount,
        duplicateCount: current.duplicateCount,
        ...(await scheduleAfterCommit(saved)),
      };
    });

  // No network operation runs under the queue. Callers must check again at dispatch.
  return {
    open,
    bind,
    unbind,
    revokeMatches,
    update,
    isCurrent,
    previewRepair,
    applyRepair,
    list: () => serial(read),
    reschedule: () => serial(async () => alignAlarm(await read())),
  };
}

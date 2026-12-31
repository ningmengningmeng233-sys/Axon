import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import {
  computeCageOpenRemainingMs,
  createDashboardCageSection,
  isCageReportedOpen,
} from './cage.ts';
import type { CageView } from '../shared/ipc.ts';

class FakeElement {
  tagName: string;
  hidden = false;
  innerHTML = '';
  onclick: ((ev: { target: unknown }) => void) | null = null;
  private kids: FakeElement[] = [];
  private attrs = new Map<string, string>();
  det = { open: false, ontoggle: null as (() => void) | null };

  constructor(tag = 'DIV') {
    this.tagName = tag;
  }

  setAttribute(k: string, v: string) {
    this.attrs.set(k, v);
  }
  getAttribute(k: string): string | null {
    return this.attrs.get(k) ?? null;
  }
  replaceChildren(...nodes: FakeElement[]) {
    this.kids = nodes;
    if (nodes.length === 0) this.innerHTML = '';
  }
  querySelector(sel: string): unknown {
    if (sel === 'details') return this.det;
    return null;
  }
  closest(sel: string): FakeElement | null {
    if (sel === '[data-cage-read]' && this.attrs.has('data-cage-read')) return this;
    return null;
  }
  get childCount(): number {
    return this.kids.length;
  }
}

interface FakeTimerEnv {
  activeCount: () => number;
  advanceBy: (ms: number) => void;
  now: () => number;
}

const origSetTimeout = globalThis.setTimeout;
const flushAsync = () => new Promise<void>((r) => origSetTimeout(r, 2));

function withCageEnv<T>(
  invokeHandler: (cmd: string) => Promise<unknown>,
  run: (ctx: {
    host: FakeElement;
    hostEl: HTMLElement;
    doc: {
      hidden: boolean;
      visibilityState: string;
      dispatch: (type: string) => void;
    };
    timers: FakeTimerEnv;
    clickRead: () => void;
  }) => Promise<T>,
): Promise<T> {
  const globals = globalThis as Record<string, unknown>;
  const prevWin = globals.window;
  const prevDoc = globals.document;
  const prevEl = globals.Element;
  const prevSetTimeout = globals.setTimeout;
  const prevClearTimeout = globals.clearTimeout;

  let nowMs = 1_797_500_000_000;
  let nextTid = 1;
  const pending = new Map<number, { fireAt: number; fn: () => void }>();
  const listeners = new Map<string, Array<() => void>>();

  const doc = {
    hidden: false,
    visibilityState: 'visible',
    addEventListener(type: string, fn: () => void) {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    removeEventListener(type: string, fn: () => void) {
      listeners.set(
        type,
        (listeners.get(type) ?? []).filter((f) => f !== fn),
      );
    },
    dispatch(type: string) {
      for (const fn of [...(listeners.get(type) ?? [])]) fn();
    },
  };

  globals.Element = FakeElement;
  globals.document = doc;
  globals.window = {
    __TAURI_INTERNALS__: {
      invoke: invokeHandler,
    },
  };
  globals.setTimeout = ((fn: () => void, delay = 0) => {
    const id = nextTid++;
    pending.set(id, { fireAt: nowMs + Math.max(0, delay), fn });
    return id as unknown as ReturnType<typeof setTimeout>;
  }) as unknown as typeof setTimeout;
  globals.clearTimeout = ((id: ReturnType<typeof setTimeout>) => {
    pending.delete(id as unknown as number);
  }) as unknown as typeof clearTimeout;

  const host = new FakeElement('DIV');
  const hostEl = host as unknown as HTMLElement;
  const timers: FakeTimerEnv = {
    activeCount: () => pending.size,
    now: () => nowMs,
    advanceBy: (ms: number) => {
      nowMs += ms;
      for (const [id, entry] of [...pending.entries()]) {
        if (entry.fireAt <= nowMs) {
          pending.delete(id);
          entry.fn();
        }
      }
    },
  };

  const clickRead = () => {
    const btn = new FakeElement('BUTTON');
    btn.setAttribute('data-cage-read', '');
    host.onclick?.({ target: btn });
  };

  return run({ host, hostEl, doc, timers, clickRead }).finally(() => {
    globals.window = prevWin;
    globals.document = prevDoc;
    globals.Element = prevEl;
    globals.setTimeout = prevSetTimeout;
    globals.clearTimeout = prevClearTimeout;
  });
}

test('uninstalled host hides entry silently and never queries status', async () => {
  let candidateCalls = 0;
  let statusCalls = 0;

  await withCageEnv(async (cmd) => {
    if (cmd === 'cage_candidate') {
      candidateCalls += 1;
      return false;
    }
    if (cmd === 'cage_status_once') {
      statusCalls += 1;
      return null;
    }
    return null;
  }, async ({ host, hostEl, timers }) => {
    const ctrl = createDashboardCageSection(hostEl, { now: timers.now });
    try {
      ctrl.setActive(true);
      await flushAsync();
      assert.equal(candidateCalls, 1);
      assert.equal(statusCalls, 0);
      assert.equal(host.hidden, true);
      assert.equal(host.innerHTML, '');
      assert.equal(timers.activeCount(), 0);
    } finally {
      ctrl.dispose();
    }
  });
});

test('installed host renders collapsed card with zero status calls until user clicks', async () => {
  let candidateCalls = 0;
  let statusCalls = 0;

  await withCageEnv(async (cmd) => {
    if (cmd === 'cage_candidate') {
      candidateCalls += 1;
      return true;
    }
    if (cmd === 'cage_status_once') {
      statusCalls += 1;
      return null;
    }
    return null;
  }, async ({ host, hostEl, timers }) => {
    const ctrl = createDashboardCageSection(hostEl, { now: timers.now });
    try {
      ctrl.setActive(true);
      await flushAsync();
      assert.equal(candidateCalls, 1);
      assert.equal(statusCalls, 0);
      assert.equal(host.hidden, false);
      assert.match(host.innerHTML, /本机环境状态（只读）/);
      assert.match(host.innerHTML, /读取本机状态/);
      assert.doesNotMatch(host.innerHTML, /<details[^>]*\bopen\b/);
      assert.doesNotMatch(host.innerHTML, /原应用报告网络已放行/);
      assert.equal(timers.activeCount(), 0);
    } finally {
      ctrl.dispose();
    }
  });
});

test('30 consecutive manual queries run cleanly and leave zero lingering timers after dispose', async () => {
  let statusCalls = 0;

  await withCageEnv(async (cmd) => {
    if (cmd === 'cage_candidate') return true;
    if (cmd === 'cage_status_once') {
      statusCalls += 1;
      const now = 1_797_500_000_000;
      const view: CageView = {
        environment: 'running',
        network: 'reported_open',
        checkedAt: now,
        expiresAt: now + 30_000,
      };
      return view;
    }
    return null;
  }, async ({ host, hostEl, timers, clickRead }) => {
    const ctrl = createDashboardCageSection(hostEl, { now: timers.now });
    try {
      ctrl.setActive(true);
      await flushAsync();

      for (let i = 0; i < 30; i += 1) {
        clickRead();
        await flushAsync();
        assert.equal(timers.activeCount(), 1, `query #${i + 1} must keep exactly 1 active expiry timer`);
      }

      assert.equal(statusCalls, 30);
      assert.match(host.innerHTML, /原应用报告网络已放行/);
    } finally {
      ctrl.dispose();
      assert.equal(timers.activeCount(), 0, 'dispose must clear all timers');
    }
  });
});

test('8s TTL withdraws green light on exact 8000ms expiration', async () => {
  await withCageEnv(async (cmd) => {
    if (cmd === 'cage_candidate') return true;
    if (cmd === 'cage_status_once') {
      const now = 1_797_500_000_000;
      return {
        environment: 'running',
        network: 'reported_open',
        checkedAt: now,
        expiresAt: now + 8_000,
      } satisfies CageView;
    }
    return null;
  }, async ({ host, hostEl, timers, clickRead }) => {
    const ctrl = createDashboardCageSection(hostEl, { now: timers.now });
    try {
      ctrl.setActive(true);
      await flushAsync();
      clickRead();
      await flushAsync();

      assert.match(host.innerHTML, /原应用报告网络已放行/);
      assert.equal(timers.activeCount(), 1);

      // 7,999ms: still green
      timers.advanceBy(7_999);
      assert.match(host.innerHTML, /原应用报告网络已放行/);
      assert.equal(timers.activeCount(), 1);

      // +1ms = 8,000ms: green light MUST be withdrawn promptly
      timers.advanceBy(1);
      assert.equal(timers.activeCount(), 0);
      assert.doesNotMatch(host.innerHTML, /原应用报告网络已放行/);
      assert.match(host.innerHTML, /未放行/);
      assert.match(host.innerHTML, /已到期/);
    } finally {
      ctrl.dispose();
    }
  });
});

test('tab switch and page visibility hide withdraw green light and never restore stale green on return', async () => {
  let statusCalls = 0;

  await withCageEnv(async (cmd) => {
    if (cmd === 'cage_candidate') return true;
    if (cmd === 'cage_status_once') {
      statusCalls += 1;
      const now = 1_797_500_000_000;
      return {
        environment: 'running',
        network: 'reported_open',
        checkedAt: now,
        expiresAt: now + 60_000,
      } satisfies CageView;
    }
    return null;
  }, async ({ host, hostEl, doc, timers, clickRead }) => {
    const ctrl = createDashboardCageSection(hostEl, { now: timers.now });
    try {
      ctrl.setActive(true);
      await flushAsync();

      // 1. Query -> green light on, then switch away from overview -> green withdrawn
      clickRead();
      await flushAsync();
      assert.match(host.innerHTML, /原应用报告网络已放行/);
      assert.equal(timers.activeCount(), 1);

      ctrl.setActive(false);
      assert.equal(timers.activeCount(), 0);
      assert.doesNotMatch(host.innerHTML, /原应用报告网络已放行/);

      // Return to overview: must NOT restore stale green light or auto-query
      ctrl.setActive(true);
      await flushAsync();
      assert.equal(statusCalls, 1);
      assert.doesNotMatch(host.innerHTML, /原应用报告网络已放行/);

      // 2. Query again -> green light on, then document.hidden=true -> withdrawn & timer cleared
      clickRead();
      await flushAsync();
      assert.match(host.innerHTML, /原应用报告网络已放行/);
      assert.equal(timers.activeCount(), 1);

      doc.hidden = true;
      doc.visibilityState = 'hidden';
      doc.dispatch('visibilitychange');
      assert.equal(timers.activeCount(), 0);
      assert.doesNotMatch(host.innerHTML, /原应用报告网络已放行/);

      // Visible again: must NOT restore stale green light
      doc.hidden = false;
      doc.visibilityState = 'visible';
      doc.dispatch('visibilitychange');
      await flushAsync();
      assert.equal(statusCalls, 2);
      assert.doesNotMatch(host.innerHTML, /原应用报告网络已放行/);
    } finally {
      ctrl.dispose();
    }
  });
});

test('VITE_ENABLE_P1=0 / enableP1=false disables Cage entry completely', async () => {
  let calls = 0;
  await withCageEnv(async () => {
    calls += 1;
    return true;
  }, async ({ host, hostEl, timers, clickRead }) => {
    const ctrl = createDashboardCageSection(hostEl, { enableP1: false, now: timers.now });
    try {
      ctrl.setActive(true);
      await flushAsync();
      clickRead();
      await flushAsync();
      assert.equal(calls, 0);
      assert.equal(host.hidden, true);
      assert.equal(host.innerHTML, '');
      assert.equal(timers.activeCount(), 0);
    } finally {
      ctrl.dispose();
    }
  });
});

test('helper predicates, 4-theme CSS variables >=12px, sanitization, and no 7th top-level tab', () => {
  const now = 1_797_500_000_000;
  assert.equal(isCageReportedOpen(null, now), false);
  assert.equal(
    isCageReportedOpen(
      { environment: 'running', network: 'reported_open', checkedAt: now, expiresAt: now },
      now,
    ),
    false,
  );
  assert.equal(
    computeCageOpenRemainingMs(
      { environment: 'running', network: 'reported_open', checkedAt: now, expiresAt: now + 8_000 },
      now,
    ),
    8_000,
  );

  const root = new URL('../../', import.meta.url);
  const cageSrc = readFileSync(new URL('src/dashboard/cage.ts', root), 'utf8');
  const dashMain = readdirSync(new URL('src/dashboard', root))
    .filter((n) => n.endsWith('.ts') && !n.endsWith('.test.ts'))
    .map((n) => readFileSync(new URL(`src/dashboard/${n}`, root), 'utf8'))
    .join('\n');
  const dashHtml = readFileSync(new URL('dashboard.html', root), 'utf8');
  const dashCss = readFileSync(new URL('src/dashboard/dashboard.css', root), 'utf8');

  assert.match(cageSrc, /VITE_ENABLE_P1/);
  assert.match(cageSrc, /VITE_FUSION_TIER/);
  assert.doesNotMatch(cageSrc, /\bany\b|@ts-ignore/);
  assert.doesNotMatch(cageSrc, /C:\\Users|127\.0\.0\.1/);

  // Cage remains mounted inside #overviewPane (never adds a cage top-level tab); v2.6.0 adds approved 'rules' tab (total 7)
  const tabs = [...dashHtml.matchAll(/data-tab="([^"]+)"/g)].map((m) => m[1]);
  assert.equal(tabs.length, 7);
  assert.ok(tabs.includes('rules'));
  assert.ok(!tabs.includes('cage'));

  // Mounted inside #overviewPane only
  assert.match(dashMain, /createDashboardCageSection/);
  assert.match(dashMain, /dashCageHost/);

  // CSS rules under .cage-* use only theme variables (zero hex/rgb) and font-size >= 12px
  const cageCssIdx = dashCss.indexOf('.cage-card');
  assert.ok(cageCssIdx >= 0, 'dashboard.css must define .cage-card');
  const cageCss = dashCss.slice(cageCssIdx);
  assert.doesNotMatch(cageCss, /#[0-9a-fA-F]{3,8}\b|rgba?\(/);
  const smallFonts = [...cageCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)].filter(
    (m) => Number(m[1]) < 12,
  );
  assert.equal(smallFonts.length, 0);
});

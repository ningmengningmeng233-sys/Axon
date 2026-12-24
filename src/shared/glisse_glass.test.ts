import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import {
  attachGlissePress,
  attachSwitchPulse,
  clearRimCache,
  computeRimData,
  getRimCacheSize,
  initGlisseGlass,
  shouldUseCssRimFallback,
} from './glisse_glass.ts';
import { renderIcon, renderIconHtml, type IconName } from './icons.ts';
import {
  accentInk,
  applyAppearanceToDocument,
  normalizeAppearance,
  THEME_PRESETS,
} from './themes.ts';
import { ipc, isTauriRuntime } from './ipc.ts';

test('computeRimData generates deterministic RGBA rim buffer and caches by geometry & theme', () => {
  clearRimCache();
  assert.equal(getRimCacheSize(), 0);

  const a = computeRimData(120, 48, 12, { theme: 'dark', shine: 0.85 });
  assert.equal(a.width, 120);
  assert.equal(a.height, 48);
  assert.equal(a.radius, 12);
  assert.equal(a.data.length, 120 * 48 * 4);
  assert.equal(getRimCacheSize(), 1);

  // Top-left rim area should have non-zero specular alpha; interior center should be 0
  const tlIdx = (1 * 120 + 12) * 4;
  const centerIdx = (24 * 120 + 60) * 4;
  assert.ok(a.data[tlIdx + 3] > 0, 'expected lit rim alpha near top-left edge');
  assert.equal(a.data[centerIdx + 3], 0, 'expected transparent center interior');

  const b = computeRimData(120, 48, 12, { theme: 'dark', shine: 0.85 });
  assert.equal(a, b, 'repeated identical rim request must hit static cache');
  assert.equal(getRimCacheSize(), 1);

  const c = computeRimData(120, 48, 12, { theme: 'light', shine: 0.65 });
  assert.notEqual(a, c);
  assert.equal(getRimCacheSize(), 2);

  clearRimCache();
  assert.equal(getRimCacheSize(), 0);
});

test('renderIconHtml & renderIcon produce 1.5px stroke SVG with strict accessibility attributes', () => {
  const requiredIcons: IconName[] = [
    'settings',
    'status',
    'tunnel',
    'cloud',
    'wechat',
    'gemini',
    'pinky',
    'adb',
    'phone',
    'apps',
    'copy',
    'refresh',
    'trash',
    'info',
    'warning',
    'check',
    'bolt',
    'shield',
  ];

  for (const name of requiredIcons) {
    const html = renderIconHtml(name, { size: 16 });
    assert.match(html, /^<svg\b[^>]*viewBox="0 0 24 24"/);
    assert.match(html, /stroke="currentColor"/);
    assert.match(html, /stroke-width="1\.5"/);
    assert.match(html, /stroke-linecap="round"/);
    assert.match(html, /stroke-linejoin="round"/);
    assert.match(html, /fill="none"/);
    assert.match(html, /aria-hidden="true"/);
    assert.doesNotMatch(html, /[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/u);
  }

  const labeledHtml = renderIconHtml('settings', { size: 18, label: '打开设置' });
  assert.match(labeledHtml, /role="img"/);
  assert.match(labeledHtml, /aria-label="打开设置"/);
  assert.doesNotMatch(labeledHtml, /aria-hidden="true"/);

  // Verify DOM element builder with minimal document mock
  const createdAttrs: Record<string, string> = {};
  const mockSvg = {
    style: {} as Record<string, string>,
    innerHTML: '',
    setAttribute: (k: string, v: string) => {
      createdAttrs[k] = v;
    },
  };
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document: unknown }).document = {
    createElementNS: () => mockSvg,
  };
  try {
    renderIcon('wechat', { size: 20, label: '微信通道' });
    assert.equal(createdAttrs['stroke-width'], '1.5');
    assert.equal(createdAttrs.stroke, 'currentColor');
    assert.equal(createdAttrs.role, 'img');
    assert.equal(createdAttrs['aria-label'], '微信通道');
  } finally {
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});

test('themes.ts injects all Glisse tokens across 4 presets, suppresses transition smear, and never sets body.style.zoom', () => {
  const props = new Map<string, string>();
  const classes = new Set<string>();
  const bodyStyle: Record<string, unknown> = {
    zoom: '125%',
    removeProperty: (k: string) => {
      if (k === 'zoom') delete bodyStyle.zoom;
    },
  };
  const doc = {
    documentElement: {
      dataset: {} as Record<string, string>,
      classList: {
        add: (c: string) => classes.add(c),
        remove: (c: string) => classes.delete(c),
        contains: (c: string) => classes.has(c),
      },
      offsetWidth: 400,
      style: {
        setProperty: (k: string, v: string) => props.set(k, v),
        removeProperty: (k: string) => props.delete(k),
      },
    },
    querySelector: () => null,
    body: { style: bodyStyle },
  } as unknown as Document;

  for (const preset of THEME_PRESETS) {
    props.clear();
    applyAppearanceToDocument({ theme_preset: preset.id, ui_zoom: 125 }, preset.baseTheme, doc);
    for (const token of [
      '--lg-fill',
      '--lg-on',
      '--lg-off',
      '--lg-destructive',
      '--lg-foreground',
      '--lg-glass',
      '--lg-blur',
      '--lg-rim-shine',
      '--lg-corner-shape',
      '--horizon-a',
      '--specular-top',
      '--shadow-border',
      '--image-outline',
    ]) {
      assert.ok(props.has(token), `${preset.id} missing ${token}`);
    }
    assert.equal('zoom' in bodyStyle, false, `${preset.id} must clear/avoid CSS body.style.zoom`);
  }

  assert.equal(classes.has('is-theme-switching'), true, 'theme switch adds .is-theme-switching synchronously');

  assert.equal(normalizeAppearance({ ui_zoom: 40 }).ui_zoom, 75);
  assert.equal(normalizeAppearance({ ui_zoom: 200 }).ui_zoom, 150);
});

test('glisse.css, prism_fx.ts, THIRD_PARTY_NOTICES.md and ipc.ts satisfy Glisse & Wave 1/2 contracts', async () => {
  const root = new URL('../../', import.meta.url);
  const notices = readFileSync(new URL('THIRD_PARTY_NOTICES.md', root), 'utf8');
  assert.match(notices, /0kzh\/glisse/);
  assert.match(notices, /Sword-New-New\/Gemini-Bridge/);
  assert.match(notices, /MIT License/);

  const glisseCss = readFileSync(new URL('src/shared/glisse.css', root), 'utf8');
  assert.match(glisseCss, /--lg-corner-shape:\s*squircle/);
  assert.match(glisseCss, /prefers-reduced-motion:\s*reduce/);
  assert.match(glisseCss, /prefers-reduced-transparency:\s*reduce/);
  assert.match(glisseCss, /:focus-visible/);
  assert.match(glisseCss, /overscroll-behavior:\s*contain/);
  assert.match(glisseCss, /scrollbar-width:\s*thin/);
  assert.match(glisseCss, /::-webkit-scrollbar-thumb/);
  assert.match(glisseCss, /\.is-theme-switching/);
  assert.equal(glisseCss.includes('.ios-switch'), true);
  assert.match(glisseCss, /\.ios-switch\s*\{[^}]*width:\s*38px[^}]*height:\s*22px/);
  assert.match(glisseCss, /\.ios-switch::after\s*\{[^}]*width:\s*18px[^}]*height:\s*18px/);
  assert.match(glisseCss, /translate3d\(16px,\s*-50%,\s*0\)/);
  assert.match(glisseCss, /width:\s*24px;[^}]*scale\(1\.06\)/);
  assert.match(glisseCss, /translate3d\(10px,\s*-50%,\s*0\)/);
  assert.match(glisseCss, /cubic-bezier\(0\.34,\s*1\.56,\s*0\.64,\s*1\)/);
  assert.match(glisseCss, /backdrop-filter:\s*blur\(4px\)\s*saturate\(165%\)/);
  assert.match(glisseCss, /\[data-glisse-rim-fallback="css"\]::before/);

  for (const m of glisseCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)) {
    assert.ok(Number(m[1]) >= 12, `glisse.css font-size ${m[1]}px must be >= 12px`);
  }

  const prismFxSrc = readFileSync(new URL('src/shared/prism_fx.ts', root), 'utf8');
  assert.match(prismFxSrc, /smoked-glass|dataset\.surfaceStyle === 'glass'/);
  assert.match(prismFxSrc, /prefers-reduced-motion/);
  for (const cls of ['.limit-provider-card', '.bd-row', '.subview-card', '.cmp-card', '.trend-chart-card']) {
    assert.ok(prismFxSrc.includes(cls), `CARD_SELECTOR missing ${cls}`);
  }

  const themesSrc = readFileSync(new URL('src/shared/themes.ts', root), 'utf8');
  assert.doesNotMatch(themesSrc, /body\.style\.zoom\s*=/);

  const ipcDir = new URL('src/shared/ipc', root);
  const ipcSrc = [
    existsSync(new URL('src/shared/ipc.ts', root)) ? readFileSync(new URL('src/shared/ipc.ts', root), 'utf8') : '',
    ...(existsSync(ipcDir)
      ? readdirSync(ipcDir)
          .filter((n) => n.endsWith('.ts') && !n.endsWith('.test.ts'))
          .sort()
          .map((n) => readFileSync(new URL(`src/shared/ipc/${n}`, root), 'utf8'))
      : []),
  ].join('\n');
  assert.doesNotMatch(ipcSrc, /急停/);
  assert.match(ipcSrc, /allow_similar_prefix/);
  assert.match(ipcSrc, /OAuthPairing/);
  assert.match(ipcSrc, /WindowScreenshot/);

  assert.equal(isTauriRuntime(), false);
  assert.equal(typeof ipc.showMainPanel, 'function');
  assert.equal(typeof ipc.revokeCommandPrefix, 'function');
  assert.equal(typeof ipc.getAwayReadinessEnv, 'function');
  assert.equal(typeof ipc.getGeminiBridgeStatus, 'function');
  assert.equal(typeof ipc.issueGeminiPathToken, 'function');
  assert.equal(typeof ipc.revokeGeminiPathToken, 'function');
  assert.equal(typeof ipc.registerGeminiExtensionHost, 'function');
  assert.equal(typeof ipc.openGeminiExtensionFolder, 'function');
  assert.equal(typeof ipc.getPinkyStatus, 'function');
  assert.equal(typeof ipc.setPinkyBridgeEnabled, 'function');
  assert.equal(typeof ipc.savePinkyAgentToken, 'function');
  assert.equal(typeof ipc.launchPinkyApp, 'function');

  // Static preview fallbacks never crash when !isTauriRuntime()
  const away = await ipc.getAwayReadinessEnv();
  assert.equal(typeof away.platform, 'string');
  const gem = await ipc.getGeminiBridgeStatus();
  assert.equal(gem.has_token, false);
  const pinky = await ipc.getPinkyStatus();
  assert.equal(pinky.installed, false);

  // initGlisseGlass returns idempotent cleanup in non-DOM environment
  const dispose = initGlisseGlass(null as unknown as Document);
  assert.equal(typeof dispose, 'function');
  dispose();
});

test('accent buttons preserve readable foregrounds across the four themes and custom colours', () => {
  assert.deepEqual(THEME_PRESETS.map((p) => accentInk(p.colors.accent)), ['#000000', '#000000', '#ffffff', '#000000']);
  assert.equal(accentInk('#000000'), '#ffffff');
  assert.equal(accentInk('#ffff00'), '#000000');
  assert.equal(accentInk('#757575'), '#ffffff');
  assert.equal(accentInk('#767676'), '#000000');
});

test('shouldUseCssRimFallback degrades cards >1024px or extreme aspect ratios cleanly and restores below threshold', () => {
  assert.equal(shouldUseCssRimFallback(360, 616), false);
  assert.equal(shouldUseCssRimFallback(1024, 400), false);
  assert.equal(shouldUseCssRimFallback(1025, 400), true);
  assert.equal(shouldUseCssRimFallback(400, 1025), true);
  assert.equal(shouldUseCssRimFallback(1000, 60), true);
  assert.equal(shouldUseCssRimFallback(0, 100), true);

  let width = 1440;
  let height = 180;
  const props = new Map<string, string>();
  const card = {
    dataset: {} as Record<string, string>,
    style: {
      setProperty: (k: string, v: string) => props.set(k, v),
      removeProperty: (k: string) => props.delete(k),
    },
    getBoundingClientRect: () => ({ width, height }),
  };
  const globals = globalThis as Record<string, unknown>;
  const prevResizeObserver = globals.ResizeObserver;
  const prevMutationObserver = globals.MutationObserver;
  const prevHtmlEl = globals.HTMLElement;
  const roRef: { cb: ((entries: Array<{ target: unknown }>) => void) | null } = { cb: null };
  globals.HTMLElement = class {};
  Object.setPrototypeOf(card, (globals.HTMLElement as { prototype: object }).prototype);
  globals.ResizeObserver = class {
    constructor(cb: (entries: Array<{ target: unknown }>) => void) {
      roRef.cb = cb;
    }
    observe() {}
    disconnect() {}
  };
  globals.MutationObserver = class {
    observe() {}
    disconnect() {}
  };
  const doc = {
    documentElement: { dataset: {} as Record<string, string> },
    body: {},
    querySelectorAll: () => [card],
    addEventListener: () => {},
    removeEventListener: () => {},
  } as unknown as Document;

  try {
    const dispose = initGlisseGlass(doc);
    assert.equal(card.dataset.glisseRimFallback, 'css');
    assert.equal(props.has('--lg-rim'), false);

    // Shrink back below 1024px -> clears fallback marker
    width = 640;
    height = 220;
    roRef.cb?.([{ target: card }]);
    assert.equal(card.dataset.glisseRimFallback, undefined);
    dispose();
  } finally {
    globals.ResizeObserver = prevResizeObserver;
    globals.MutationObserver = prevMutationObserver;
    globals.HTMLElement = prevHtmlEl;
  }
});

test('attachGlissePress excludes .ios-switch and attachSwitchPulse toggles .is-switching for enabled switches', async () => {
  type Listener = (ev: Record<string, unknown>) => void;
  const listeners = new Map<string, Listener[]>();
  const classes = new Set<string>();
  const props = new Map<string, string>();

  const sw = {
    disabled: false,
    classList: {
      add: (c: string) => classes.add(c),
      remove: (c: string) => classes.delete(c),
      contains: (c: string) => classes.has(c),
    },
    style: {
      setProperty: (k: string, v: string) => props.set(k, v),
      removeProperty: (k: string) => props.delete(k),
    },
    closest: (sel: string) => (sel.includes('ios-switch') ? sw : null),
  };

  const root = {
    addEventListener: (type: string, fn: Listener) => {
      const list = listeners.get(type) ?? [];
      list.push(fn);
      listeners.set(type, list);
    },
    removeEventListener: (type: string, fn: Listener) => {
      listeners.set(type, (listeners.get(type) ?? []).filter((f) => f !== fn));
    },
  } as unknown as Document;

  const globals = globalThis as Record<string, unknown>;
  const prevHtmlEl = globals.HTMLElement;
  globals.HTMLElement = class {};
  Object.setPrototypeOf(sw, (globals.HTMLElement as { prototype: object }).prototype);

  try {
    const detachPress = attachGlissePress(root);
    const detachPulse = attachSwitchPulse(root, 20);

    // Even if an .ios-switch also carries .lg-interactive, attachGlissePress must ignore it
    classes.add('lg-interactive');
    classes.add('ios-switch');
    for (const fn of listeners.get('pointerdown') ?? []) {
      fn({ isPrimary: true, button: 0, pointerId: 1, clientX: 5, clientY: 5, target: sw });
    }
    assert.equal(props.has('--lg-press-scale'), false);
    assert.equal(classes.has('is-pressing'), true);

    for (const fn of listeners.get('pointerup') ?? []) fn({ pointerId: 1 });
    assert.equal(classes.has('is-pressing'), false);

    // Enabled switch change adds .is-switching and auto-clears after pulseMs
    for (const fn of listeners.get('change') ?? []) fn({ target: sw });
    assert.equal(classes.has('is-switching'), true);
    await new Promise((r) => setTimeout(r, 35));
    assert.equal(classes.has('is-switching'), false);

    // Disabled switch must not receive .is-switching
    sw.disabled = true;
    for (const fn of listeners.get('change') ?? []) fn({ target: sw });
    assert.equal(classes.has('is-switching'), false);

    detachPulse();
    detachPress();
  } finally {
    globals.HTMLElement = prevHtmlEl;
  }
});

test('attachSwitchPulse clears .is-pressing on pointerleave and document mouseleave', () => {
  type Listener = (ev: Record<string, unknown>) => void;
  const rootListeners = new Map<string, Listener[]>();
  const docListeners = new Map<string, Listener[]>();
  const classes = new Set<string>();

  const sw = {
    disabled: false,
    classList: {
      add: (c: string) => classes.add(c),
      remove: (c: string) => classes.delete(c),
      contains: (c: string) => classes.has(c),
    },
    closest: (sel: string) => (sel.includes('ios-switch') ? sw : null),
  };

  const mkTarget = (map: Map<string, Listener[]>) => ({
    addEventListener: (type: string, fn: Listener) => {
      const list = map.get(type) ?? [];
      list.push(fn);
      map.set(type, list);
    },
    removeEventListener: (type: string, fn: Listener) => {
      map.set(type, (map.get(type) ?? []).filter((f) => f !== fn));
    },
  });

  const root = mkTarget(rootListeners) as unknown as HTMLElement;
  const globals = globalThis as Record<string, unknown>;
  const prevDoc = globals.document;
  globals.document = mkTarget(docListeners);

  try {
    const detach = attachSwitchPulse(root, 20);

    for (const fn of rootListeners.get('pointerdown') ?? []) {
      fn({ isPrimary: true, button: 0, target: sw });
    }
    assert.equal(classes.has('is-pressing'), true);

    // Dragging outside root clears .is-pressing via pointerleave
    for (const fn of rootListeners.get('pointerleave') ?? []) fn({});
    assert.equal(classes.has('is-pressing'), false);

    // Dragging outside window clears .is-pressing via document mouseleave
    for (const fn of rootListeners.get('pointerdown') ?? []) {
      fn({ isPrimary: true, button: 0, target: sw });
    }
    assert.equal(classes.has('is-pressing'), true);
    for (const fn of docListeners.get('mouseleave') ?? []) fn({});
    assert.equal(classes.has('is-pressing'), false);

    detach();
    assert.equal((rootListeners.get('pointerleave') ?? []).length, 0);
    assert.equal((docListeners.get('mouseleave') ?? []).length, 0);
  } finally {
    globals.document = prevDoc;
  }
});

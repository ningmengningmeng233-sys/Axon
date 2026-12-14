import type { AppearanceConfig, BackgroundImagePayload, ThemeMode } from './ipc.ts';
import { DEFAULT_APPEARANCE_CONFIG } from './ipc.ts';

export interface ThemePalette {
  accent: string;
  bg: string;
  text: string;
  muted: string;
}

export type SurfaceStyle = 'optical' | 'glass';

export interface ThemeSurfaceTokens {
  floor: string;
  card: string;
  elevated: string;
  popover: string;
  specularTop: string;
  hairline: string;
  cardBorder: string;
  horizonA: string;
  horizonB: string;
  rimStops: string;
  heatmap: readonly [string, string, string, string, string];
}

export interface ThemePreset {
  id: string;
  label: string;
  surfaceStyle: SurfaceStyle;
  tagline: string;
  baseTheme: ThemeMode;
  colors: ThemePalette;
  surface: ThemeSurfaceTokens;
  defaultOpacity: number;
  defaultBlur: number;
}

export const THEME_PRESETS: ReadonlyArray<ThemePreset> = [
  {
    id: 'obsidian-prism',
    label: '黑曜光学',
    surfaceStyle: 'optical',
    tagline: '深空黑曜 · 棱镜追光',
    baseTheme: 'obsidian',
    colors: { accent: '#669df6', bg: '#0e0e11', text: '#f2f2f5', muted: '#8a8a98' },
    surface: {
      floor: '#09090b',
      card: '#141418',
      elevated: '#1c1c22',
      popover: '#16161c',
      specularTop: 'rgba(255,255,255,.115)',
      hairline: 'rgba(218,228,255,.085)',
      cardBorder: 'rgba(218,228,255,.115)',
      horizonA: 'rgba(102,157,246,.15)',
      horizonB: 'rgba(155,114,203,.1)',
      rimStops: 'rgba(255,255,255,.78) 0%,#669df6 28%,#9b72cb 58%,#fbbc04 86%,transparent 100%',
      heatmap: ['rgba(255,255,255,.045)', 'rgba(66,133,244,.24)', 'rgba(102,157,246,.5)', 'rgba(138,180,248,.78)', '#dbeafe'],
    },
    defaultOpacity: 95,
    defaultBlur: 18,
  },
  {
    id: 'warm-carbon',
    label: '暖炭玄岩',
    surfaceStyle: 'optical',
    tagline: '暖陶玄岩 · 柔和护眼',
    baseTheme: 'obsidian',
    colors: { accent: '#d97757', bg: '#141413', text: '#f2efe9', muted: '#a39e93' },
    surface: {
      floor: '#10100f',
      card: '#1b1a18',
      elevated: '#24221f',
      popover: '#181715',
      specularTop: 'rgba(255,248,236,.095)',
      hairline: 'rgba(245,235,220,.085)',
      cardBorder: 'rgba(245,235,220,.12)',
      horizonA: 'rgba(217,119,87,.14)',
      horizonB: 'rgba(246,189,96,.09)',
      rimStops: 'rgba(255,246,238,.76) 0%,#f6bd60 28%,#f0a37e 58%,#d97757 86%,transparent 100%',
      heatmap: ['rgba(255,248,236,.045)', 'rgba(217,119,87,.24)', 'rgba(232,144,104,.5)', 'rgba(246,189,96,.78)', '#fde68a'],
    },
    defaultOpacity: 95,
    defaultBlur: 18,
  },
  {
    id: 'daylight-crystal',
    label: '白昼冷晶',
    surfaceStyle: 'optical',
    tagline: '冷白瓷感 · 白昼通透',
    baseTheme: 'light',
    colors: { accent: '#2563eb', bg: '#f4f7fb', text: '#0f172a', muted: '#5b6b82' },
    surface: {
      floor: '#e9eff7',
      card: '#ffffff',
      elevated: '#edf3fb',
      popover: '#fcfdff',
      specularTop: 'rgba(255, 255, 255, 0.96)',
      hairline: 'rgba(15, 23, 42, 0.09)',
      cardBorder: 'rgba(15, 23, 42, 0.11)',
      horizonA: 'rgba(37,99,235,.1)',
      horizonB: 'rgba(124,58,237,.06)',
      rimStops: '#2563eb 0%,#7c3aed 40%,#0284c7 75%,transparent 100%',
      heatmap: ['rgba(15,23,42,.06)', 'rgba(37, 99, 235, 0.22)', 'rgba(37,99,235,.46)', 'rgba(29,78,216,.74)', '#1d4ed8'],
    },
    defaultOpacity: 96,
    defaultBlur: 16,
  },
  {
    id: 'smoked-glass',
    label: '烟熏玻璃',
    surfaceStyle: 'glass',
    tagline: '通透磨砂 · 适配壁纸',
    baseTheme: 'dark',
    colors: { accent: '#b7ead4', bg: '#303438', text: '#eef5fb', muted: '#a3adbb' },
    surface: {
      floor: 'rgba(48,52,56,.68)',
      card: 'rgba(255,255,255,.048)',
      elevated: 'rgba(255,255,255,.095)',
      popover: 'rgba(16,21,30,.94)',
      specularTop: 'rgba(255,255,255,.12)',
      hairline: 'rgba(232,238,244,.13)',
      cardBorder: 'rgba(232,238,244,.16)',
      horizonA: 'rgba(183,234,212,.08)',
      horizonB: 'rgba(115,189,245,.06)',
      rimStops: 'rgba(255,255,255,.45) 0%,#b7ead4 45%,#73bdf5 80%,transparent 100%',
      heatmap: ['rgba(255, 255, 255, 0.045)', 'rgba(90,170,255,.24)', 'rgba(115, 189, 245, 0.48)', 'rgba(148,212,255,.78)', '#b8e6ff'],
    },
    defaultOpacity: 68,
    defaultBlur: 32,
  },
];

const LEGACY_PRESET_MAP: Readonly<Record<string, string>> = {
  obsidian: 'obsidian-prism',
  'violet-nebula': 'obsidian-prism',
  porcelain: 'daylight-crystal',
  'amber-dusk': 'warm-carbon',
  'emerald-aurora': 'smoked-glass',
};

function findPreset(id: string): ThemePreset | undefined {
  return THEME_PRESETS.find((preset) => preset.id === id);
}

const HEX_RE = /^#[0-9a-fA-F]{6}$/;

export function isValidHex(value: unknown): value is string {
  return typeof value === 'string' && HEX_RE.test(value.trim());
}

export function normalizeHex(value: unknown): string | null {
  return isValidHex(value) ? value.trim().toLowerCase() : null;
}

export function hexToRgbTriplet(hex: string): string {
  const clean = hex.replace('#', '');
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `${r}, ${g}, ${b}`;
}

/** Select the higher contrast foreground for any preset or user accent. */
export function accentInk(hex: string): string {
  const linear = [1, 3, 5].map((i) => {
    const c = parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  const luminance = linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
  return (luminance + 0.05) ** 2 >= 0.0525 ? '#000000' : '#ffffff';
}

export function isLightHex(hex: string | null | undefined): boolean {
  if (!isValidHex(hex)) return false;
  const clean = hex.replace('#', '');
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return (0.299 * r + 0.587 * g + 0.114 * b) / 255 > 0.6;
}

export function resolveThemePreset(presetId: string | null | undefined, fallbackTheme?: ThemeMode): ThemePreset {
  const id = String(presetId || '').trim().toLowerCase();
  const mapped = LEGACY_PRESET_MAP[id] ?? id;
  const byId = findPreset(mapped);
  if (byId) return byId;
  if (id === 'default') return THEME_PRESETS[0];
  if (fallbackTheme === 'dark') return findPreset('smoked-glass') ?? THEME_PRESETS[0];
  if (fallbackTheme === 'obsidian') return findPreset('obsidian-prism') ?? THEME_PRESETS[0];
  if (fallbackTheme === 'light') return findPreset('daylight-crystal') ?? THEME_PRESETS[0];
  return THEME_PRESETS[0];
}

export function clampNumber(value: unknown, min: number, max: number, fallback: number): number {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, Math.round(n)));
}

const BG_DATA_URL_RE = /^data:image\/(png|jpeg|jpg|webp|gif);base64,[A-Za-z0-9+/=]+$/i;
const BG_REV_RE = /^[A-Za-z0-9_-]{1,64}$/;

let bgCache: BackgroundImagePayload | null = null;
let bgDesiredRev: string | null = null;
let bgInFlight: { rev: string; promise: Promise<void> } | null = null;

export function primeBackgroundCache(rev: string, dataUrl: string): void {
  const cleanRev = rev.trim();
  const cleanUrl = dataUrl.trim();
  if (BG_REV_RE.test(cleanRev) && BG_DATA_URL_RE.test(cleanUrl)) {
    bgCache = { rev: cleanRev, data_url: cleanUrl };
    bgDesiredRev = cleanRev;
  }
}

export function clearBackgroundCache(): void {
  bgCache = null;
  bgDesiredRev = null;
}

function applyBgCssToDoc(doc: Document | null | undefined, dataUrl: string | null): void {
  if (!doc?.documentElement) return;
  const rootStyle = doc.documentElement.style;
  const shell = doc.querySelector('.shell, .dash-shell');
  if (dataUrl && BG_DATA_URL_RE.test(dataUrl)) {
    const safeUrl = dataUrl.replace(/"/g, '%22');
    rootStyle.setProperty('--custom-background-image', `url("${safeUrl}")`);
    shell?.classList.add('has-custom-background');
  } else {
    rootStyle.removeProperty('--custom-background-image');
    shell?.classList.remove('has-custom-background');
  }
}

export async function syncCustomBackground(
  rev: string | null | undefined,
  fetcher: () => Promise<BackgroundImagePayload | null>,
  doc: Document | null | undefined = typeof document !== 'undefined' ? document : null,
): Promise<void> {
  const cleanRev = typeof rev === 'string' && BG_REV_RE.test(rev.trim()) ? rev.trim() : null;
  bgDesiredRev = cleanRev;
  if (!cleanRev) {
    bgCache = null;
    applyBgCssToDoc(doc, null);
    return;
  }
  if (bgCache && bgCache.rev === cleanRev) {
    applyBgCssToDoc(doc, bgCache.data_url);
    return;
  }
  if (bgInFlight && bgInFlight.rev === cleanRev) {
    await bgInFlight.promise;
    return;
  }
  const task = (async () => {
    try {
      const payload = await fetcher();
      if (bgDesiredRev !== cleanRev) return;
      if (payload && BG_DATA_URL_RE.test(payload.data_url.trim())) {
        const activeRev = BG_REV_RE.test(payload.rev.trim()) ? payload.rev.trim() : cleanRev;
        bgCache = { rev: activeRev, data_url: payload.data_url.trim() };
        applyBgCssToDoc(doc, bgCache.data_url);
      } else {
        bgCache = null;
        applyBgCssToDoc(doc, null);
      }
    } catch {
      // Ignore background fetch error so UI remains responsive
    } finally {
      if (bgInFlight?.rev === cleanRev) bgInFlight = null;
    }
  })();
  bgInFlight = { rev: cleanRev, promise: task };
  await task;
}

export function normalizeAppearance(
  input: Partial<AppearanceConfig> | null | undefined,
  fallbackTheme?: ThemeMode,
): AppearanceConfig {
  const preset = resolveThemePreset(input?.theme_preset, fallbackTheme);
  const rawRev = typeof input?.background_image_rev === 'string' ? input.background_image_rev.trim() : '';
  return {
    theme_preset: preset.id,
    glass_opacity: clampNumber(input?.glass_opacity, 15, 100, DEFAULT_APPEARANCE_CONFIG.glass_opacity),
    glass_blur: clampNumber(input?.glass_blur, 0, 64, DEFAULT_APPEARANCE_CONFIG.glass_blur),
    ui_zoom: clampNumber(input?.ui_zoom, 75, 150, DEFAULT_APPEARANCE_CONFIG.ui_zoom),
    windows_backdrop: input?.windows_backdrop === 'blur' ? 'blur' : 'acrylic',
    accent_color: normalizeHex(input?.accent_color),
    background_image_rev: BG_REV_RE.test(rawRev) ? rawRev : null,
    background_opacity: clampNumber(input?.background_opacity, 0, 100, DEFAULT_APPEARANCE_CONFIG.background_opacity),
  };
}

export function applyAppearanceToDocument(
  appearanceInput: Partial<AppearanceConfig> | null | undefined,
  themeHint?: ThemeMode,
  doc: Document | null | undefined = typeof document !== 'undefined' ? document : null,
): AppearanceConfig {
  const resolved = normalizeAppearance(appearanceInput, themeHint);
  if (!doc || !doc.documentElement) return resolved;

  const preset = resolveThemePreset(resolved.theme_preset, themeHint);
  const accent = resolved.accent_color ?? preset.colors.accent;
  const accentRgb = hexToRgbTriplet(accent);
  const bgRgb = hexToRgbTriplet(preset.colors.bg);
  const light = isLightHex(preset.colors.bg);
  const dataTheme: ThemeMode = light ? 'light' : preset.baseTheme;
  const alpha = (resolved.glass_opacity / 100).toFixed(2);
  const bgImgAlpha = (resolved.background_opacity / 100).toFixed(2);
  const blurFilter = `blur(${resolved.glass_blur}px) saturate(125%)`;
  const surface = preset.surface;

  const rootStyle = doc.documentElement.style;
  const isSwitching =
    doc.documentElement.dataset.themePreset !== preset.id ||
    doc.documentElement.dataset.theme !== dataTheme;
  if (isSwitching && doc.documentElement.classList) {
    doc.documentElement.classList.add('is-theme-switching');
    void doc.documentElement.offsetWidth;
  }

  doc.documentElement.dataset.theme = dataTheme;
  doc.documentElement.dataset.themePreset = preset.id;
  doc.documentElement.dataset.surfaceStyle = preset.surfaceStyle;

  const isGlass = preset.surfaceStyle === 'glass';
  const glassShellAlpha = isGlass
    ? Math.min(0.35, resolved.glass_opacity / 100).toFixed(2)
    : alpha;
  const hasBgImage = Boolean(resolved.background_image_rev);
  const adaptiveCardAlpha = hasBgImage
    ? Math.max(0.52, 1 - resolved.background_opacity / 160).toFixed(2)
    : '1.00';

  const vars: Record<string, string> = {
    'color-scheme': light ? 'light' : 'dark',
    '--glass-rgb': bgRgb,
    '--glass-alpha': alpha,
    '--glass-shell-alpha': glassShellAlpha,
    '--glass-a': alpha,
    '--glass-blur': isGlass ? '0px' : `${resolved.glass_blur}px`,
    '--glass-filter': isGlass ? 'none' : blurFilter,
    '--gl': `rgba(${bgRgb}, ${glassShellAlpha})`,
    '--accent': accent,
    '--lg-accent-ink': accentInk(accent),
    '--ac': accent,
    '--accent-rgb': accentRgb,
    '--ar': accentRgb,
    '--as': `rgba(${accentRgb}, 0.14)`,
    '--text': preset.colors.text,
    '--tx': preset.colors.text,
    '--muted': preset.colors.muted,
    '--mu': preset.colors.muted,
    '--number': light ? '#0f141c' : '#f4fbf8',
    '--nm': light ? '#0f141c' : '#f4fbf8',
    '--overlay-rgb': light ? '15,18,24' : '255,255,255',
    '--ov': light ? '15,22,34' : '255,255,255',
    '--line-rgb': light ? '24,28,36' : '232,238,244',
    '--ln-rgb': light ? '18,26,40' : '232,238,244',
    '--panel-rgb': light ? '248,250,253' : '16,21,30',
    '--pn': light ? '244,247,252' : '16,21,29',
    '--sunken-rgb': light ? '188,196,206' : '4,8,13',
    '--sk': light ? '150,164,182' : '4,8,13',
    '--success': light ? '#18794e' : '#b7ead4',
    '--ok': light ? '#157a4f' : '#b7ead4',
    '--success-rgb': light ? '24,121,78' : '183,234,212',
    '--or': light ? '21,122,79' : '183,234,212',
    '--ui-zoom': String(resolved.ui_zoom / 100),
    '--background-image-alpha': bgImgAlpha,
    '--card-bg-opacity': adaptiveCardAlpha,
    '--surface-floor': surface.floor,
    '--surface-card': hasBgImage && !isGlass
      ? `color-mix(in srgb, ${surface.card} ${Math.round(Number(adaptiveCardAlpha) * 100)}%, transparent)`
      : surface.card,
    '--surface-elevated': surface.elevated,
    '--surface-popover': surface.popover,
    '--specular-top': surface.specularTop,
    '--hairline': surface.hairline,
    '--card-border': surface.cardBorder,
    '--horizon-a': surface.horizonA,
    '--horizon-b': surface.horizonB,
    '--prism-rim-grad': surface.rimStops,
    '--h0': surface.heatmap[0],
    '--h1': surface.heatmap[1],
    '--h2': surface.heatmap[2],
    '--h3': surface.heatmap[3],
    '--h4': surface.heatmap[4],
    '--shadow': light ? 'rgba(15, 23, 42, 0.14)' : 'rgba(0, 0, 0, 0.50)',
    '--ln': surface.hairline,
    '--ls': surface.cardBorder,
    '--cb': surface.card,
    '--ch': surface.elevated,
    '--sn': light ? 'rgba(15, 23, 42, 0.06)' : 'rgba(4, 8, 13, 0.42)',
    '--lg-fill': accent,
    '--lg-on': light ? '#18794e' : '#30d158',
    '--lg-off': light ? 'rgba(15, 23, 42, 0.16)' : 'rgba(255, 255, 255, 0.18)',
    '--lg-destructive': light ? '#dc2626' : '#f47788',
    '--lg-foreground': preset.colors.text,
    '--lg-glass': isGlass ? `rgba(${bgRgb}, ${glassShellAlpha})` : surface.card,
    '--lg-blur': isGlass ? '0px' : `${resolved.glass_blur}px`,
    '--lg-rim-shine': light ? '0.65' : '0.85',
    '--lg-corner-shape': 'squircle',
    '--shadow-border': light
      ? '0 0 0 1px oklch(0 0 0 / 0.06), 0 1px 2px -1px oklch(0 0 0 / 0.06), 0 2px 4px 0 oklch(0 0 0 / 0.04)'
      : '0 0 0 1px oklch(1 0 0 / 0.08)',
    '--shadow-border-hover': light
      ? '0 0 0 1px oklch(0 0 0 / 0.1), 0 2px 6px -1px oklch(0 0 0 / 0.08)'
      : '0 0 0 1px oklch(1 0 0 / 0.13)',
    '--image-outline': light ? 'oklch(0 0 0 / 0.1)' : 'oklch(1 0 0 / 0.1)',
  };

  for (const [k, v] of Object.entries(vars)) {
    rootStyle.setProperty(k, v);
  }

  if (resolved.background_image_rev && bgCache?.rev === resolved.background_image_rev) {
    applyBgCssToDoc(doc, bgCache.data_url);
  } else if (!resolved.background_image_rev) {
    applyBgCssToDoc(doc, null);
  }

  // Native WebviewWindow::set_zoom handles ui_zoom in Rust; clear any legacy CSS zoom
  doc.body?.style?.removeProperty?.('zoom');

  if (isSwitching && doc.documentElement.classList) {
    const cls = doc.documentElement.classList;
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(() => cls.remove('is-theme-switching'));
    } else if (typeof setTimeout === 'function') {
      const t = setTimeout(() => cls.remove('is-theme-switching'), 0) as unknown as { unref?: () => void };
      t.unref?.();
    }
  }
  return resolved;
}

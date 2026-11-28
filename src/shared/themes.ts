import type { AppearanceConfig, ThemeMode } from './ipc.ts';
import { DEFAULT_APPEARANCE_CONFIG } from './ipc.ts';

export interface ThemePalette {
  accent: string;
  bg: string;
  text: string;
  muted: string;
}

export interface ThemePreset {
  id: string;
  label: string;
  baseTheme: ThemeMode;
  colors: ThemePalette;
  defaultOpacity: number;
  defaultBlur: number;
}

export const THEME_PRESETS: ReadonlyArray<ThemePreset> = [
  {
    id: 'smoked-glass',
    label: '烟熏玻璃',
    baseTheme: 'dark',
    colors: { accent: '#b7ead4', bg: '#303438', text: '#eef5fb', muted: '#a3adbb' },
    defaultOpacity: 68,
    defaultBlur: 32,
  },
  {
    id: 'obsidian',
    label: '曜石深空',
    baseTheme: 'obsidian',
    colors: { accent: '#cde4ff', bg: '#0b0c0e', text: '#eceef2', muted: '#8f949c' },
    defaultOpacity: 82,
    defaultBlur: 36,
  },
  {
    id: 'porcelain',
    label: '冰雾瓷白',
    baseTheme: 'light',
    colors: { accent: '#2563eb', bg: '#f2f5fa', text: '#1c1f26', muted: '#5b626d' },
    defaultOpacity: 74,
    defaultBlur: 28,
  },
  {
    id: 'emerald-aurora',
    label: '极光苍翠',
    baseTheme: 'dark',
    colors: { accent: '#5eead4', bg: '#152326', text: '#ecfdf5', muted: '#94a3b8' },
    defaultOpacity: 70,
    defaultBlur: 34,
  },
  {
    id: 'amber-dusk',
    label: '琥珀暮霭',
    baseTheme: 'dark',
    colors: { accent: '#f4a073', bg: '#261e1c', text: '#fef3e8', muted: '#b3a49d' },
    defaultOpacity: 72,
    defaultBlur: 30,
  },
  {
    id: 'violet-nebula',
    label: '星云紫雾',
    baseTheme: 'obsidian',
    colors: { accent: '#b394f4', bg: '#1b182a', text: '#f4f1ff', muted: '#a49ec2' },
    defaultOpacity: 72,
    defaultBlur: 34,
  },
];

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
  const byId = THEME_PRESETS.find((preset) => preset.id === id);
  if (byId) return byId;
  if (id === 'default' || fallbackTheme === 'dark') return THEME_PRESETS[0];
  if (fallbackTheme === 'obsidian') return THEME_PRESETS[1];
  if (fallbackTheme === 'light') return THEME_PRESETS[2];
  return THEME_PRESETS[0];
}

export function clampNumber(value: unknown, min: number, max: number, fallback: number): number {
  const n = Number(value);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(min, Math.min(max, Math.round(n)));
}

export function normalizeAppearance(
  input: Partial<AppearanceConfig> | null | undefined,
  fallbackTheme?: ThemeMode,
): AppearanceConfig {
  const preset = resolveThemePreset(input?.theme_preset, fallbackTheme);
  return {
    theme_preset: preset.id,
    glass_opacity: clampNumber(input?.glass_opacity, 15, 100, DEFAULT_APPEARANCE_CONFIG.glass_opacity),
    glass_blur: clampNumber(input?.glass_blur, 0, 64, DEFAULT_APPEARANCE_CONFIG.glass_blur),
    ui_zoom: clampNumber(input?.ui_zoom, 75, 150, DEFAULT_APPEARANCE_CONFIG.ui_zoom),
    windows_backdrop: input?.windows_backdrop === 'blur' ? 'blur' : 'acrylic',
    accent_color: normalizeHex(input?.accent_color),
    background_image:
      typeof input?.background_image === 'string' && input.background_image.trim().length > 0
        ? input.background_image.trim()
        : null,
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

  const rootStyle = doc.documentElement.style;
  doc.documentElement.dataset.theme = dataTheme;
  doc.documentElement.dataset.themePreset = preset.id;

  const vars: Record<string, string> = {
    'color-scheme': light ? 'light' : 'dark',
    '--glass-rgb': bgRgb,
    '--glass-alpha': alpha,
    '--glass-a': alpha,
    '--glass-blur': `${resolved.glass_blur}px`,
    '--glass-filter': blurFilter,
    '--gl': `rgba(${bgRgb}, ${alpha})`,
    '--accent': accent,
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
    '--overlay-rgb': light ? '15, 18, 24' : '255, 255, 255',
    '--ov': light ? '15, 22, 34' : '255, 255, 255',
    '--line-rgb': light ? '24, 28, 36' : '232, 238, 244',
    '--ln-rgb': light ? '18, 26, 40' : '232, 238, 244',
    '--panel-rgb': light ? '248, 250, 253' : '16, 21, 30',
    '--pn': light ? '244, 247, 252' : '16, 21, 29',
    '--sunken-rgb': light ? '188, 196, 206' : '4, 8, 13',
    '--sk': light ? '150, 164, 182' : '4, 8, 13',
    '--success': light ? '#18794e' : '#b7ead4',
    '--ok': light ? '#157a4f' : '#b7ead4',
    '--success-rgb': light ? '24, 121, 78' : '183, 234, 212',
    '--or': light ? '21, 122, 79' : '183, 234, 212',
    '--ui-zoom': String(resolved.ui_zoom / 100),
    '--background-image-alpha': bgImgAlpha,
  };

  for (const [k, v] of Object.entries(vars)) {
    rootStyle.setProperty(k, v);
  }

  const shell = doc.querySelector('.shell');
  if (resolved.background_image) {
    const safeUrl = resolved.background_image.replace(/"/g, '%22');
    rootStyle.setProperty('--custom-background-image', `url("${safeUrl}")`);
    shell?.classList.add('has-custom-background');
  } else {
    rootStyle.removeProperty('--custom-background-image');
    shell?.classList.remove('has-custom-background');
  }

  if (doc.body) {
    doc.body.style.zoom = `${resolved.ui_zoom}%`;
  }
  return resolved;
}

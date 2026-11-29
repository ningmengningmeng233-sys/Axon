// Pixel-grid-aligned 20x20 brand icons for AI clients & models (crisp at 18-20px on dark & light surfaces).
import { getVendorColor } from './format.ts';

export type BrandIconKey =
  | 'antigravity' | 'commandcode' | 'lingoball' | 'zcode' | 'claude' | 'codex' | 'cherrystudio'
  | 'muse' | 'gemini' | 'deepseek' | 'cursor' | 'ollama' | 'lmstudio' | 'qoder' | 'qwen'
  | 'kimi' | 'minimax' | 'zhipu' | 'openrouter' | 'copilot' | 'windsurf' | 'trae' | 'opencode' | 'generic';

let gradSeq = 0;

const escAttr = (s: string) =>
  s.replace(/[&"'<>]/g, (c) => (c === '&' ? '&amp;' : c === '"' ? '&quot;' : c === "'" ? '&#39;' : c === '<' ? '&lt;' : '&gt;'));

const BRAND_RULES: ReadonlyArray<readonly [BrandIconKey, RegExp, RegExp?]> = [
  ['antigravity', /^antigravity/, /antigravity/],
  ['commandcode', /^(?:command-?code|cmdc)$/, /command ?code/],
  ['lingoball', /lingoball|lingohub|智枢/, /lingoball|lingohub/],
  ['zcode', /^zcode$/, /zcode/],
  ['cherrystudio', /^cherry-?studio$/, /cherry/],
  ['muse', /muse/, /muse/],
  ['claude', /^claude/, /claude|anthropic/],
  ['codex', /^(?:codex|openai|gpt-|o[134](?:[-.]|$))/, /gpt|codex|openai/],
  ['cursor', /^cursor$/, /cursor/],
  ['ollama', /^ollama$/, /ollama/],
  ['lmstudio', /^lm-?studio$/, /lmstudio/],
  ['qoder', /^qoder(?:cn)?$/, /qoder/],
  ['qwen', /^qwen/, /qwen|alibaba/],
  ['kimi', /^kimi|moonshot/, /kimi|moonshot/],
  ['minimax', /^minimax/, /minimax/],
  ['zhipu', /^(?:zai|zhipu|glm)/, /glm|zhipu|zai/],
  ['deepseek', /deepseek|^dsh$/, /deepseek/],
  ['openrouter', /^openrouter$/, /openrouter/],
  ['copilot', /^(?:github)?copilot$/, /copilot/],
  ['windsurf', /^windsurf$/, /windsurf/],
  ['trae', /^trae$/, /trae/],
  ['opencode', /^opencode$/, /opencode/],
  ['gemini', /^gemini/, /gemini|google/],
];

export function resolveBrandIconKey(idOrModel: string | null | undefined, providerHint?: string | null): BrandIconKey {
  const primary = String(idOrModel ?? '').trim().toLowerCase();
  const raw = `${primary} ${providerHint ?? ''}`.trim().toLowerCase();
  if (!raw) return 'generic';
  for (const [k, pRe] of BRAND_RULES) if (pRe.test(primary)) return k;
  for (const [k, , rRe] of BRAND_RULES) if (rRe?.test(raw)) return k;
  return 'generic';
}

const STATIC_BODY: Partial<Record<BrandIconKey, string>> = {
  commandcode: '<path d="M7 7V5a2 2 0 1 0-2 2h10a2 2 0 1 0-2-2v10a2 2 0 1 0 2-2H5a2 2 0 1 0 2 2V7Z" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/>',
  lingoball: '<polygon points="10,2 2.5,15.5 6.2,15.5 10,8.2" fill="currentColor"/><polygon points="10,2 17.5,15.5 13.8,15.5 10,8.2" fill="currentColor" fill-opacity=".48"/><polygon points="10,12 13,15.5 10,18.5 7,15.5" fill="#10B981"/>',
  zcode: '<path d="M2.5 3h7.6L8 6H2.5V3ZM12.1 3h5.4L7.9 17H2.5L12.1 3ZM12 14h5.5v3H9.9L12 14Z" fill="currentColor"/>',
  cherrystudio: '<path d="M6.5 11.5C7 7.5 8.8 4.8 11 3c-.2 2.8 1.2 5.4 2.5 8.5" stroke="#4ADE80" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M11 3c2.4-.5 4.3.5 4.8 2.2-1.8.8-3.6.3-4.8-2.2Z" fill="#4ADE80"/><circle cx="6.2" cy="13.8" r="4.2" fill="#FF555E"/><circle cx="13.8" cy="13.8" r="4.2" fill="#FF4452"/><circle cx="4.8" cy="12.4" r="1.1" fill="#FFD6D9"/><circle cx="12.4" cy="12.4" r="1.1" fill="#FFD6D9"/>',
  claude: '<g stroke="#E27D60" stroke-width="1.85" stroke-linecap="round"><line x1="10" y1="2" x2="10" y2="18"/><line x1="14.7" y1="3.5" x2="5.3" y2="16.5"/><line x1="17.6" y1="7.5" x2="2.4" y2="12.5"/><line x1="17.6" y1="12.5" x2="2.4" y2="7.5"/><line x1="14.7" y1="16.5" x2="5.3" y2="3.5"/></g><circle cx="10" cy="10" r="2.6" fill="#E27D60"/>',
  codex: '<path d="M9.2 8.7V6.4c0-.2.1-.3.2-.4L14 3.4c.6-.4 1.4-.5 2.1-.5 2.9 0 4.7 2.2 4.7 4.6v.5L16 5.2a.8.8 0 00-.9 0L9.2 8.7zm10.6 8.8v-5.4c0-.3-.1-.6-.4-.7l-6-3.5 2-1.1a.4.4 0 01.5 0l4.5 2.6c1.3.8 2.2 2.4 2.2 3.9 0 1.8-1.1 3.5-2.8 4.2zM7.8 12.7l-2-1.1c-.2-.1-.2-.2-.2-.4V5.9c0-2.5 2-4.5 4.6-4.5 1 0 1.9.3 2.7.9L8.2 5.1c-.3.2-.4.4-.4.7v6.9zM12 15.1l-2.8-1.6v-3.3L12 8.7l2.8 1.6v3.3L12 15.1zm1.8 7.2c-1 0-1.9-.3-2.7-.9l4.7-2.7c.3-.2.4-.4.4-.7v-6.9l2 1.1c.2.1.2.2.2.4v5.2c0 2.5-2 4.5-4.6 4.5zm-5.6-5.3L3.6 14.4c-1.3-.8-2.2-2.4-2.2-3.9a4.5 4.5 0 012.8-4.2v5.4c0 .3.1.6.4.7l5.9 3.4-2 1.1a.4.4 0 01-.5 0zm-.3 3.9c-2.7 0-4.7-2-4.7-4.5v-.6l4.7 2.7c.3.2.6.2.9 0l6-3.4v2.3c0 .2-.1.3-.2.4l-4.5 2.6c-.6.4-1.4.5-2.1.5zm5.9 2.8a5.9 5.9 0 005.8-4.8C22.3 18.3 24 15.8 24 13.3c0-1.7-.7-3.3-2-4.4a6 6 0 00-5.8-7.4c-.6 0-1.3.1-1.9.3A6 6 0 0010.2 0a5.9 5.9 0 00-5.8 4.8C1.7 5.4 0 7.9 0 10.5c0 1.7.7 3.3 2 4.4a6 6 0 005.8 7.4c.6 0 1.3-.1 1.9-.3a6 6 0 004.2 1.7z" fill="#10B981" fill-rule="evenodd"/>',
  deepseek: '<path d="M18.6 4.4c-1.2.4-2.1 1-2.7 1.8-.3-1.4-1.2-2.6-2.5-3.1-.3 1.4.2 2.9 1.4 4.1-.4.6-.8 1.2-1.3 1.7-1.4-1.7-3.4-2.8-5.7-2.8C4.1 6.1 1.4 8.7 1.4 12c0 3.1 2.8 5.4 6.6 5.4 3.8 0 6.8-2.2 7.8-6.4.3-1.1.4-1.9.4-2.5 1.4-.5 2.4-1.7 2.8-3.5.1-.4-.1-.7-.4-.6Z" fill="#4D6BFE"/><path d="M4.2 11.4c1.6.1 3.3 1 4.6 2.3.8.8 1.6 1.6 2.5 2-2.4.5-5-.3-6.4-1.9-.6-.7-.8-1.5-.7-2.4Z" fill="#FFF" fill-opacity=".28"/><circle cx="7.2" cy="9.8" r="1" fill="#FFF"/>',
  qoder: '<path d="M9.5 3C13.3 3 16.5 5.8 16.5 9.8v4.7c0 1.4-1 2.5-2.4 2.5h-1.8l-1.1-1a6.4 6.4 0 0 1-1.7.2C5.6 16.2 3 13.5 3 9.6 3 5.8 5.8 3 9.5 3Zm.2 3.1c-2 0-3.4 1.5-3.4 3.5s1.4 3.5 3.4 3.5c1.5 0 2.7-.8 3.2-2v-3c-.5-1.2-1.7-2-3.2-2Z" fill="currentColor"/>',
  cursor: '<path d="M10 1.5 17.8 6v8L10 18.5 2.2 14V6L10 1.5Z" fill="currentColor" fill-opacity=".22" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M10 10 17.4 6.2 10 18.2V10Zm0 0L2.6 6.2H17.4L10 10Z" fill="currentColor"/>',
  ollama: '<path fill-rule="evenodd" clip-rule="evenodd" d="M6.8 2.5c-.8 0-1.4 1.6-1.3 4-1.3.9-2 2.4-1.7 4.2.2 1.1.7 2 1.3 2.5-.5 1.3-.4 2.8.2 4.3h9.4c.6-1.5.7-3 .2-4.3.6-.5 1.1-1.4 1.3-2.5.3-1.8-.4-3.3-1.7-4.2.1-2.4-.5-4-1.3-4-.7 0-1.3 1.2-1.6 3a5.6 5.6 0 0 0-3.2 0c-.3-1.8-.9-3-1.6-3ZM7.8 9a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4Zm4.4 0a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4ZM10 11.8c-1.3 0-2.3.6-2.3 1.4 0 .8 1 1.4 2.3 1.4s2.3-.6 2.3-1.4c0-.8-1-1.4-2.3-1.4Z" fill="currentColor"/>',
  lmstudio: '<rect x="2" y="3" width="14" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="2" y="3" width="9" height="2" rx="1" fill="#818CF8"/><rect x="5" y="7" width="13" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="5" y="7" width="9" height="2" rx="1" fill="#818CF8"/><rect x="3" y="11" width="13" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="3" y="11" width="9" height="2" rx="1" fill="#818CF8"/><rect x="6" y="15" width="12" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="6" y="15" width="7" height="2" rx="1" fill="#818CF8"/>',
  qwen: '<path d="M19.7 2.8h-5.9c0-.3-.1-.5-.2-.7L12.8.7A1.5 1.5 0 0011.6 0H10c-.5 0-1 .3-1.3.7L6.3 4.9a1.5 1.5 0 000 1.5l.8 1.4c.3.4.7.7 1.3.7h11.4c.5 0 1-.3 1.3-.7l.8-1.4a1.5 1.5 0 000-1.5l-.8-1.4c-.3-.4-.8-.7-1.4-.7zM.2 9.9l3 5.1c-.2.1-.4.3-.5.5l-.8 1.4a1.5 1.5 0 000 1.5l.8 1.4c.3.4.7.7 1.3.7h4.8c.5 0 1-.3 1.3-.7l.8-1.4a1.5 1.5 0 000-1.5L5.1 7.1a1.5 1.5 0 00-1.3-.7H2.2c-.5 0-1 .3-1.3.7L.2 8.4a1.5 1.5 0 000 1.5m15.9 13.4l3-5.1c.2.1.5.2.7.2h1.6c.5 0 1-.3 1.3-.7l.8-1.4a1.5 1.5 0 000-1.5L21 10.6a1.5 1.5 0 00-1.3-.7h-1.6c-.5 0-1 .3-1.3.7l-5.7 9.8a1.5 1.5 0 000 1.5l.8 1.4c.3.4.7.7 1.3.7h1.6c.5 0 1-.3 1.3-.7z" fill="#818CF8"/>',
  kimi: '<circle cx="16.5" cy="3.5" r="2" fill="#2589FF"/><path d="M3 3h3v6.2L12.5 3H16l-6.4 6.5L16.8 17h-3.9l-5.4-5.7-1.5 1.5V17H3V3Z" fill="currentColor"/>',
  openrouter: '<path d="M15.4 3.5a4.2 4.2 0 1 1 0 8.4l4 4.2c.5.5.1 1.4-.6 1.4H7.1a7 7 0 1 1 0-14h8.3ZM7.1 6.3a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 0 0 0-8.4Z" fill="#818CF8" fill-rule="evenodd"/>',
  copilot: '<path fill-rule="evenodd" clip-rule="evenodd" d="M10 2.5c3.6 0 6.2 1.8 6.8 5.2l1.2 1.3c.3.4.5.9.5 1.4v2.3c0 .4-.2.8-.6 1-2.5 1.6-5.2 2.8-7.9 2.8S4.6 15.3 2.1 13.7a1.2 1.2 0 01-.6-1v-2.3c0-.5.2-1 .5-1.4l1.2-1.3C3.8 4.3 6.4 2.5 10 2.5ZM4.5 9.2v4c1.8.9 3.7 1.3 5.5 1.3s3.7-.4 5.5-1.3v-4c-.9.5-2.1.7-3.4.4-.7-.2-1.4-.6-2.1-.6s-1.4.4-2.1.6c-1.3.3-2.5.1-3.4-.4Zm3.2 1.3a.9.9 0 01.9.9v1.5a.9.9 0 11-1.8 0v-1.5c0-.5.4-.9.9-.9Zm4.6 0a.9.9 0 01.9.9v1.5a.9.9 0 11-1.8 0v-1.5c0-.5.4-.9.9-.9Z" fill="currentColor"/>',
  windsurf: '<path d="M19 4.5a1.8 1.8 0 00-1.8 1.8v4a1.5 1.5 0 01-2.7.8L10.8 5.2a1.8 1.8 0 00-3.3 1v4a1.5 1.5 0 01-2.7.8L1 5.2v3.6l4.4 6.4a1.8 1.8 0 003.3-1v-4a1.5 1.5 0 012.7-.8l3.7 5.5a1.8 1.8 0 003.3-1v-4A1.5 1.5 0 0119.5 8V4.5H19Z" fill="#06B6D4"/>',
  trae: '<path d="M2 3h16v14H5v-3H2V3Zm3 3v8h10V6H5Zm4.5 2 2 2-2 2-2-2 2-2Zm5 0 2 2-2 2-2-2 2-2Z" fill="#32F08C" fill-rule="evenodd"/>',
  opencode: '<path d="M3 5l5 5-5 5M10 15h7" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>',
};

function buildBrandSvg(key: BrandIconKey, label?: string, fallbackId?: string): string {
  const n = ++gradSeq;
  const vb = key === 'codex' || key === 'qwen' ? 24 : 20;
  let body = STATIC_BODY[key];
  if (!body) {
    if (key === 'antigravity') {
      const p = 'M2.5 17.5C5.6 12.2 7.5 2.5 10 2.5s4.4 9.7 7.5 15c-2.2-1.1-4.1-4.6-7.5-4.6s-5.3 3.5-7.5 4.6Z';
      body = `<defs><linearGradient id="ag-${n}" x1="3" y1="17" x2="15" y2="3" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#3B82F6"/><stop offset="46%" stop-color="#22C55E"/><stop offset="76%" stop-color="#FACC15"/><stop offset="100%" stop-color="#EF4444"/></linearGradient><radialGradient id="agb-${n}" cx="15.5" cy="16.5" r="10.5" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#38BDF8"/><stop offset="55%" stop-color="#3B82F6" stop-opacity=".85"/><stop offset="100%" stop-color="#3B82F6" stop-opacity="0"/></radialGradient></defs><path d="${p}" fill="url(#ag-${n})"/><path d="${p}" fill="url(#agb-${n})"/>`;
    } else if (key === 'muse') {
      body = `<defs><linearGradient id="ms-${n}" x1="2" y1="4" x2="18" y2="16" gradientUnits="userSpaceOnUse"><stop stop-color="#60A5FA"/><stop offset="1" stop-color="#A78BFA"/></linearGradient></defs><path d="M2.5 15.5C3.9 8.2 5.2 4.5 6.8 4.5s2 6.8 3.2 6.8 1.6-6.8 3.2-6.8 2.9 3.7 4.3 11" stroke="url(#ms-${n})" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/>`;
    } else if (key === 'gemini') {
      body = `<defs><linearGradient id="gm-${n}" x1="2" y1="18" x2="18" y2="2" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#10B981"/><stop offset="36%" stop-color="#3B82F6"/><stop offset="70%" stop-color="#8B5CF6"/><stop offset="100%" stop-color="#F43F5E"/></linearGradient></defs><path d="M10 1C10.9 6.3 13.7 9.1 19 10c-5.3.9-8.1 3.7-9 9-.9-5.3-3.7-8.1-9-9 5.3-.9 8.1-3.7 9-9Z" fill="url(#gm-${n})"/>`;
    } else if (key === 'zhipu') {
      body = `<defs><linearGradient id="zp-${n}" x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse"><stop stop-color="#3B82F6"/><stop offset="1" stop-color="#6366F1"/></linearGradient></defs><rect x="1" y="1" width="18" height="18" rx="4" fill="url(#zp-${n})"/><path d="M4 5h12v2L8 13h8v2H4v-2l8-6H4V5Z" fill="#FFF"/>`;
    } else if (key === 'minimax') {
      body = `<defs><linearGradient id="mm-${n}" x1="2" y1="10" x2="18" y2="10" gradientUnits="userSpaceOnUse"><stop stop-color="#EC4899"/><stop offset="1" stop-color="#FB7185"/></linearGradient></defs><rect x="2" y="8" width="2.4" height="5" rx="1.2" fill="url(#mm-${n})"/><rect x="6" y="4" width="2.4" height="12" rx="1.2" fill="url(#mm-${n})"/><rect x="10" y="2" width="2.4" height="16" rx="1.2" fill="url(#mm-${n})"/><rect x="14" y="5" width="2.4" height="10" rx="1.2" fill="url(#mm-${n})"/>`;
    } else {
      const bg = escAttr(getVendorColor(fallbackId));
      const ch = escAttr(((label || fallbackId || 'A').trim().replace(/[^a-zA-Z0-9\u4e00-\u9fa5]/g, '')[0] || 'A').toUpperCase());
      body = `<rect x="1" y="1" width="18" height="18" rx="4" fill="${bg}" fill-opacity=".22" stroke="${bg}" stroke-opacity=".65" stroke-width="1"/><text x="10" y="14" text-anchor="middle" font-size="11" font-weight="700" font-family="system-ui,sans-serif" fill="${bg}">${ch}</text>`;
    }
  }
  return `<svg viewBox="0 0 ${vb} ${vb}" fill="none" aria-hidden="true">${body}</svg>`;
}

export function renderBrandIconHtml(
  idOrModel: string | null | undefined,
  options?: { provider?: string | null; label?: string; size?: number; className?: string },
): string {
  const key = resolveBrandIconKey(idOrModel, options?.provider);
  const size = options?.size ?? 18;
  const cls = options?.className ? `brand-icon ${options.className}` : 'brand-icon';
  return `<span class="${escAttr(cls)}" data-brand="${key}" style="width:${size}px;height:${size}px">${buildBrandSvg(key, options?.label, idOrModel ?? undefined)}</span>`;
}

export function createBrandIconElement(
  idOrModel: string | null | undefined,
  options?: { provider?: string | null; label?: string; size?: number; className?: string },
): HTMLElement {
  const span = document.createElement('span');
  const key = resolveBrandIconKey(idOrModel, options?.provider);
  const size = options?.size ?? 18;
  span.className = options?.className ? `brand-icon ${options.className}` : 'brand-icon';
  span.dataset.brand = key;
  span.style.width = `${size}px`;
  span.style.height = `${size}px`;
  span.innerHTML = buildBrandSvg(key, options?.label, idOrModel ?? undefined);
  return span;
}

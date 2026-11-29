// Pixel-grid-aligned 20x20 (1:1 physical pixel on 1080p 1x DPI) brand icons for AI clients & models.
// Designed specifically for crisp legibility at 18px-20px on both dark and light UI surfaces:
// - Strict integer viewBox="0 0 20 20" (zero fractional scaling at 20px!)
// - Borderless full-bleed silhouettes (no cramped squircle frames shrinking symbols to 8px)
// - Optically weighted >= 1.8px-2.5px strokes snapped to pixel centers/edges

import { getVendorColor } from './format.ts';

export type BrandIconKey =
  | 'antigravity'
  | 'commandcode'
  | 'lingoball'
  | 'zcode'
  | 'claude'
  | 'codex'
  | 'cherrystudio'
  | 'muse'
  | 'gemini'
  | 'deepseek'
  | 'cursor'
  | 'ollama'
  | 'lmstudio'
  | 'qoder'
  | 'qwen'
  | 'kimi'
  | 'minimax'
  | 'zhipu'
  | 'openrouter'
  | 'copilot'
  | 'windsurf'
  | 'trae'
  | 'opencode'
  | 'generic';

let gradSeq = 0;

function escAttr(s: string): string {
  return s.replace(/[&"'<>]/g, (ch) =>
    ch === '&' ? '&amp;' : ch === '"' ? '&quot;' : ch === "'" ? '&#39;' : ch === '<' ? '&lt;' : '&gt;',
  );
}

/**
 * Resolves either a client ID (`antigravity`, `commandcode`, `zcode`, `claude`, ...)
 * or a model/provider name (`gemini-4-hydrogen`, `claude-opus-5-5`, `gpt-5.4`, `glm-5.3`, `deepseek-v4`, ...)
 * to its canonical brand icon key.
 */
export function resolveBrandIconKey(idOrModel: string | null | undefined, providerHint?: string | null): BrandIconKey {
  const raw = `${idOrModel ?? ''} ${providerHint ?? ''}`.trim().toLowerCase();
  if (!raw) return 'generic';

  const primary = String(idOrModel ?? '').trim().toLowerCase();
  if (primary === 'antigravity' || primary.startsWith('antigravity')) return 'antigravity';
  if (primary === 'commandcode' || primary === 'command-code' || primary === 'cmdc') return 'commandcode';
  if (primary === 'lingoball' || primary === 'lingohub' || primary.includes('智枢')) return 'lingoball';
  if (primary === 'zcode') return 'zcode';
  if (primary === 'cherrystudio' || primary === 'cherry-studio') return 'cherrystudio';
  if (primary === 'muse' || primary.startsWith('muse-') || primary.includes('muse')) return 'muse';
  if (primary === 'claude' || primary.startsWith('claude')) return 'claude';
  if (primary === 'codex' || primary === 'openai' || primary.startsWith('gpt-') || /^o[134](?:[-.]|$)/.test(primary)) return 'codex';
  if (primary === 'cursor') return 'cursor';
  if (primary === 'ollama') return 'ollama';
  if (primary === 'lmstudio' || primary === 'lm-studio') return 'lmstudio';
  if (primary === 'qoder' || primary === 'qodercn') return 'qoder';
  if (primary === 'qwen' || primary.startsWith('qwen')) return 'qwen';
  if (primary === 'kimi' || primary.startsWith('kimi') || primary.includes('moonshot')) return 'kimi';
  if (primary === 'minimax' || primary.startsWith('minimax')) return 'minimax';
  if (primary === 'zai' || primary === 'zhipu' || primary.startsWith('glm')) return 'zhipu';
  if (primary === 'deepseek' || primary === 'dsh' || primary.startsWith('deepseek')) return 'deepseek';
  if (primary === 'openrouter') return 'openrouter';
  if (primary === 'copilot' || primary === 'githubcopilot') return 'copilot';
  if (primary === 'windsurf') return 'windsurf';
  if (primary === 'trae') return 'trae';
  if (primary === 'opencode') return 'opencode';
  if (primary === 'gemini' || primary.startsWith('gemini')) return 'gemini';

  if (raw.includes('antigravity')) return 'antigravity';
  if (raw.includes('commandcode') || raw.includes('command code')) return 'commandcode';
  if (raw.includes('lingoball') || raw.includes('lingohub')) return 'lingoball';
  if (raw.includes('zcode')) return 'zcode';
  if (raw.includes('cherry')) return 'cherrystudio';
  if (raw.includes('muse')) return 'muse';
  if (raw.includes('claude') || raw.includes('anthropic')) return 'claude';
  if (raw.includes('gemini') || raw.includes('google')) return 'gemini';
  if (raw.includes('gpt') || raw.includes('codex') || raw.includes('openai')) return 'codex';
  if (raw.includes('deepseek')) return 'deepseek';
  if (raw.includes('glm') || raw.includes('zhipu') || raw.includes('zai')) return 'zhipu';
  if (raw.includes('qwen') || raw.includes('alibaba')) return 'qwen';
  if (raw.includes('kimi') || raw.includes('moonshot')) return 'kimi';
  if (raw.includes('minimax')) return 'minimax';
  if (raw.includes('cursor')) return 'cursor';
  if (raw.includes('ollama')) return 'ollama';
  if (raw.includes('lmstudio')) return 'lmstudio';
  if (raw.includes('qoder')) return 'qoder';
  if (raw.includes('openrouter')) return 'openrouter';
  if (raw.includes('copilot')) return 'copilot';
  if (raw.includes('windsurf')) return 'windsurf';
  if (raw.includes('trae')) return 'trae';
  if (raw.includes('opencode')) return 'opencode';
  return 'generic';
}

function buildBrandSvg(key: BrandIconKey, label?: string, fallbackId?: string): string {
  const n = ++gradSeq;
  switch (key) {
    // Antigravity: smooth Google-spectrum multi-directional radial aura on gravity-arch A (matches Antigravity.exe)
    case 'antigravity':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><defs><linearGradient id="ag-${n}" x1="3" y1="17" x2="15" y2="3" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#3B82F6"/><stop offset="46%" stop-color="#22C55E"/><stop offset="76%" stop-color="#FACC15"/><stop offset="100%" stop-color="#EF4444"/></linearGradient><radialGradient id="agb-${n}" cx="15.5" cy="16.5" r="10.5" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#38BDF8"/><stop offset="55%" stop-color="#3B82F6" stop-opacity=".85"/><stop offset="100%" stop-color="#3B82F6" stop-opacity="0"/></radialGradient></defs><path d="M2.5 17.5C5.6 12.2 7.5 2.5 10 2.5s4.4 9.7 7.5 15c-2.2-1.1-4.1-4.6-7.5-4.6s-5.3 3.5-7.5 4.6Z" fill="url(#ag-${n})"/><path d="M2.5 17.5C5.6 12.2 7.5 2.5 10 2.5s4.4 9.7 7.5 15c-2.2-1.1-4.1-4.6-7.5-4.6s-5.3 3.5-7.5 4.6Z" fill="url(#agb-${n})"/></svg>`;

    // Command Code: pixel-snapped full-bleed ⌘ Command symbol (2px integer bars on 20x20 grid!)
    case 'commandcode':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M7 7V5a2 2 0 1 0-2 2h10a2 2 0 1 0-2-2v10a2 2 0 1 0 2-2H5a2 2 0 1 0 2 2V7Z" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/></svg>`;

    // LingoHub (智枢): full-bleed crisp faceted prism ▲ + vivid emerald diamond (adapts to dark & light!)
    case 'lingoball':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><polygon points="10,2 2.5,15.5 6.2,15.5 10,8.2" fill="currentColor"/><polygon points="10,2 17.5,15.5 13.8,15.5 10,8.2" fill="currentColor" fill-opacity=".48"/><polygon points="10,12 13,15.5 10,18.5 7,15.5" fill="#10B981"/></svg>`;

    // ZCode: exact 180-degree symmetrical 3-piece split Z matching F:\AI\ZCode\resources\icon_windows.png
    // Top bar y=3..6, bottom bar y=14..17, uniform 2px crisp diagonal cuts on both top & bottom!
    case 'zcode':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M2.5 3h7.6L8 6H2.5V3ZM12.1 3h5.4L7.9 17H2.5L12.1 3ZM12 14h5.5v3H9.9L12 14Z" fill="currentColor"/></svg>`;

    // Cherry Studio: crisp twin vibrant coral-red cherries + clean bright emerald stem & leaf (100% legible at 20px!)
    case 'cherrystudio':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M6.5 11.5C7 7.5 8.8 4.8 11 3c-.2 2.8 1.2 5.4 2.5 8.5" stroke="#4ADE80" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M11 3c2.4-.5 4.3.5 4.8 2.2-1.8.8-3.6.3-4.8-2.2Z" fill="#4ADE80"/><circle cx="6.2" cy="13.8" r="4.2" fill="#FF555E"/><circle cx="13.8" cy="13.8" r="4.2" fill="#FF4452"/><circle cx="4.8" cy="12.4" r="1.1" fill="#FFD6D9"/><circle cx="12.4" cy="12.4" r="1.1" fill="#FFD6D9"/></svg>`;

    // Muse Code / Muse Spark: full-bleed bold indigo-violet fluid M wave (2.6px crisp stroke, zero box!)
    case 'muse':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><defs><linearGradient id="ms-${n}" x1="2" y1="4" x2="18" y2="16" gradientUnits="userSpaceOnUse"><stop stop-color="#60A5FA"/><stop offset="1" stop-color="#A78BFA"/></linearGradient></defs><path d="M2.5 15.5C3.9 8.2 5.2 4.5 6.8 4.5s2 6.8 3.2 6.8 1.6-6.8 3.2-6.8 2.9 3.7 4.3 11" stroke="url(#ms-${n})" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

    // Claude / Claude Code: optically crisp symmetrical 10-ray (36 deg) Anthropic terracotta starburst
    case 'claude':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><g stroke="#E27D60" stroke-width="1.85" stroke-linecap="round"><line x1="10" y1="2" x2="10" y2="18"/><line x1="14.7" y1="3.5" x2="5.3" y2="16.5"/><line x1="17.6" y1="7.5" x2="2.4" y2="12.5"/><line x1="17.6" y1="12.5" x2="2.4" y2="7.5"/><line x1="14.7" y1="16.5" x2="5.3" y2="3.5"/></g><circle cx="10" cy="10" r="2.6" fill="#E27D60"/></svg>`;

    // Codex / OpenAI / GPT: official OpenAI blossom knot scaled cleanly to full 20x20 (bold crisp #10B981)
    case 'codex':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z" fill="#10B981" fill-rule="evenodd"/></svg>`;

    // Google Gemini: full-bleed 20x20 4-point multicolor sparkle
    case 'gemini':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><defs><linearGradient id="gm-${n}" x1="2" y1="18" x2="18" y2="2" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#10B981"/><stop offset="36%" stop-color="#3B82F6"/><stop offset="70%" stop-color="#8B5CF6"/><stop offset="100%" stop-color="#F43F5E"/></linearGradient></defs><path d="M10 1C10.9 6.3 13.7 9.1 19 10c-5.3.9-8.1 3.7-9 9-.9-5.3-3.7-8.1-9-9 5.3-.9 8.1-3.7 9-9Z" fill="url(#gm-${n})"/></svg>`;

    // DeepSeek: crisp leaping blue whale with clear twin tail flukes & sleek curved body (#4D6BFE)
    case 'deepseek':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M18.6 4.4c-1.2.4-2.1 1-2.7 1.8-.3-1.4-1.2-2.6-2.5-3.1-.3 1.4.2 2.9 1.4 4.1-.4.6-.8 1.2-1.3 1.7-1.4-1.7-3.4-2.8-5.7-2.8C4.1 6.1 1.4 8.7 1.4 12c0 3.1 2.8 5.4 6.6 5.4 3.8 0 6.8-2.2 7.8-6.4.3-1.1.4-1.9.4-2.5 1.4-.5 2.4-1.7 2.8-3.5.1-.4-.1-.7-.4-.6Z" fill="#4D6BFE"/><path d="M4.2 11.4c1.6.1 3.3 1 4.6 2.3.8.8 1.6 1.6 2.5 2-2.4.5-5-.3-6.4-1.9-.6-.7-.8-1.5-.7-2.4Z" fill="#FFFFFF" fill-opacity=".28"/><circle cx="7.2" cy="9.8" r="1" fill="#FFFFFF"/></svg>`;

    // Zhipu GLM / Z.AI: integer-snapped electric blue-indigo rounded badge + pixel-crisp Z (y=5..7, y=13..15)
    case 'zhipu':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><defs><linearGradient id="zp-${n}" x1="2" y1="2" x2="18" y2="18" gradientUnits="userSpaceOnUse"><stop stop-color="#3B82F6"/><stop offset="1" stop-color="#6366F1"/></linearGradient></defs><rect x="1" y="1" width="18" height="18" rx="4" fill="url(#zp-${n})"/><path d="M4 5h12v2L8 13h8v2H4v-2l8-6H4V5Z" fill="#FFFFFF"/></svg>`;

    // Qoder: crisp bold full-bleed extruded Q
    case 'qoder':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M9.5 3C13.3 3 16.5 5.8 16.5 9.8v4.7c0 1.4-1 2.5-2.4 2.5h-1.8l-1.1-1a6.4 6.4 0 0 1-1.7.2C5.6 16.2 3 13.5 3 9.6 3 5.8 5.8 3 9.5 3Zm.2 3.1c-2 0-3.4 1.5-3.4 3.5s1.4 3.5 3.4 3.5c1.5 0 2.7-.8 3.2-2v-3c-.5-1.2-1.7-2-3.2-2Z" fill="currentColor"/></svg>`;

    // Cursor: full-bleed crisp isometric 3D cube
    case 'cursor':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M10 1.5 17.8 6v8L10 18.5 2.2 14V6L10 1.5Z" fill="currentColor" fill-opacity=".22" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M10 10 17.4 6.2 10 18.2V10Zm0 0L2.6 6.2H17.4L10 10Z" fill="currentColor"/></svg>`;

    // Ollama: clean full-bleed llama silhouette with evenodd transparent eye/snout cutouts (works on dark & light!)
    case 'ollama':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path fill-rule="evenodd" clip-rule="evenodd" d="M6.8 2.5c-.8 0-1.4 1.6-1.3 4-1.3.9-2 2.4-1.7 4.2.2 1.1.7 2 1.3 2.5-.5 1.3-.4 2.8.2 4.3h9.4c.6-1.5.7-3 .2-4.3.6-.5 1.1-1.4 1.3-2.5.3-1.8-.4-3.3-1.7-4.2.1-2.4-.5-4-1.3-4-.7 0-1.3 1.2-1.6 3a5.6 5.6 0 0 0-3.2 0c-.3-1.8-.9-3-1.6-3ZM7.8 9a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4Zm4.4 0a1.2 1.2 0 1 0 0 2.4 1.2 1.2 0 0 0 0-2.4ZM10 11.8c-1.3 0-2.3.6-2.3 1.4 0 .8 1 1.4 2.3 1.4s2.3-.6 2.3-1.4c0-.8-1-1.4-2.3-1.4Z" fill="currentColor"/></svg>`;

    // LM Studio: exact pixel-snapped horizontal stepped bars (y=3,7,11,15 height=2!)
    case 'lmstudio':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><rect x="2" y="3" width="14" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="2" y="3" width="9" height="2" rx="1" fill="#818CF8"/><rect x="5" y="7" width="13" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="5" y="7" width="9" height="2" rx="1" fill="#818CF8"/><rect x="3" y="11" width="13" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="3" y="11" width="9" height="2" rx="1" fill="#818CF8"/><rect x="6" y="15" width="12" height="2" rx="1" fill="#818CF8" fill-opacity=".45"/><rect x="6" y="15" width="7" height="2" rx="1" fill="#818CF8"/></svg>`;

    // Qwen: official geometric knot cleanly filling 20x20
    case 'qwen':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M19.713 2.825h-5.907c0-.251-.066-.503-.196-.728L12.819.728A1.46 1.46 0 0 0 11.559 0h-1.58c-.52 0-1 .275-1.26.728l-2.42 4.19a1.45 1.45 0 0 0 0 1.453l.791 1.37c.26.448.74.727 1.26.727h11.36c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451l-.79-1.37a1.46 1.46 0 0 0-1.26-.728zM.195 9.905l2.951 5.115a1.46 1.46 0 0 0-.531.531l-.791 1.37a1.45 1.45 0 0 0 0 1.452l.79 1.37c.26.448.74.727 1.26.727h4.84c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451L5.086 7.083a1.46 1.46 0 0 0-1.26-.728h-1.58c-.52 0-1 .276-1.26.728l-.79 1.37a1.45 1.45 0 0 0 0 1.452m15.888 13.367 2.951-5.115c.217.125.469.196.728.196h1.582c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451l-2.42-4.191a1.46 1.46 0 0 0-1.259-.728h-1.582c-.52 0-1 .276-1.259.728l-5.678 9.838a1.45 1.45 0 0 0 0 1.452l.79 1.37c.26.448.74.727 1.26.727h1.582c.52 0 1-.275 1.26-.728z" fill="#818CF8"/></svg>`;

    // Kimi: crisp bold K + signature blue moonshot dot
    case 'kimi':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><circle cx="16.5" cy="3.5" r="2" fill="#2589FF"/><path d="M3 3h3v6.2L12.5 3H16l-6.4 6.5L16.8 17h-3.9l-5.4-5.7-1.5 1.5V17H3V3Z" fill="currentColor"/></svg>`;

    // MiniMax: bold crisp magenta-orange soundwave bars on integer pixel grid
    case 'minimax':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><defs><linearGradient id="mm-${n}" x1="2" y1="10" x2="18" y2="10" gradientUnits="userSpaceOnUse"><stop stop-color="#EC4899"/><stop offset="1" stop-color="#FB7185"/></linearGradient></defs><rect x="2" y="8" width="2.4" height="5" rx="1.2" fill="url(#mm-${n})"/><rect x="6" y="4" width="2.4" height="12" rx="1.2" fill="url(#mm-${n})"/><rect x="10" y="2" width="2.4" height="16" rx="1.2" fill="url(#mm-${n})"/><rect x="14" y="5" width="2.4" height="10" rx="1.2" fill="url(#mm-${n})"/></svg>`;

    // OpenRouter
    case 'openrouter':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M15.4 3.5a4.2 4.2 0 1 1 0 8.4l4 4.2c.5.5.1 1.4-.6 1.4H7.1a7 7 0 1 1 0-14h8.3ZM7.1 6.3a4.2 4.2 0 1 0 0 8.4 4.2 4.2 0 0 0 0-8.4Z" fill="#818CF8" fill-rule="evenodd"/></svg>`;

    // GitHub Copilot
    case 'copilot':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M19.245 5.364c1.322 1.36 1.877 3.216 2.11 5.817.622 0 1.2.135 1.592.654l.73.964c.21.278.323.61.323.955v2.62c0 .339-.173.669-.453.868C20.239 19.602 16.157 21.5 12 21.5c-4.6 0-9.205-2.583-11.547-4.258-.28-.2-.452-.53-.453-.868v-2.62c0-.345.113-.679.321-.956l.73-.963c.392-.517.974-.654 1.593-.654l.029-.297c.25-2.446.81-4.213 2.082-5.52 2.461-2.54 5.71-2.851 7.146-2.864h.198c1.436.013 4.685.323 7.146 2.864zm-7.244 4.328c-.284 0-.613.016-.962.05-.123.447-.305.85-.57 1.108-1.05 1.023-2.316 1.18-2.994 1.18-.638 0-1.306-.13-1.851-.464-.516.165-1.012.403-1.044.996a65.882 65.882 0 00-.063 2.884l-.002.48c-.002.563-.005 1.126-.013 1.69.002.326.204.63.51.765 2.482 1.102 4.83 1.657 6.99 1.657 2.156 0 4.504-.555 6.985-1.657a.854.854 0 00.51-.766c.03-1.682.006-3.372-.076-5.053-.031-.596-.528-.83-1.046-.996-.546.333-1.212.464-1.85.464-.677 0-1.942-.157-2.993-1.18-.266-.258-.447-.661-.57-1.108-.32-.032-.64-.049-.96-.05zm-2.525 4.013c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951zm5 0c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951z" fill="currentColor" fill-rule="evenodd"/></svg>`;

    // Windsurf
    case 'windsurf':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path clip-rule="evenodd" fill-rule="evenodd" d="M23.78 5.004h-.228a2.187 2.187 0 00-2.18 2.196v4.912c0 .98-.804 1.775-1.76 1.775a1.818 1.818 0 01-1.472-.773L13.168 5.95a2.197 2.197 0 00-1.81-.95c-1.134 0-2.154.972-2.154 2.173v4.94c0 .98-.797 1.775-1.76 1.775-.57 0-1.136-.289-1.472-.773L.408 5.098C.282 4.918 0 5.007 0 5.228v4.284c0 .216.066.426.188.604l5.475 7.889c.324.466.8.812 1.351.938 1.377.316 2.645-.754 2.645-2.117V11.89c0-.98.787-1.775 1.76-1.775h.002c.586 0 1.135.288 1.472.773l4.972 7.163a2.15 2.15 0 001.81.95c1.158 0 2.151-.973 2.151-2.173v-4.939c0-.98.787-1.775 1.76-1.775h.194c.122 0 .22-.1.22-.222V5.225a.221.221 0 00-.22-.222z" fill="#06B6D4"/></svg>`;

    // Trae
    case 'trae':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M2 3h16v14H5v-3H2V3Zm3 3v8h10V6H5Zm4.5 2 2 2-2 2-2-2 2-2Zm5 0 2 2-2 2-2-2 2-2Z" fill="#32F08C" fill-rule="evenodd"/></svg>`;

    // OpenCode: pixel-snapped crisp terminal prompt >_
    case 'opencode':
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M3 5l5 5-5 5M10 15h7" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

    // Crisp colored rounded monogram tile for any future/unlisted tool
    default: {
      const bg = getVendorColor(fallbackId);
      const ch = ((label || fallbackId || 'A').trim().replace(/[^a-zA-Z0-9\u4e00-\u9fa5]/g, '')[0] || 'A').toUpperCase();
      return `<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><rect x="1" y="1" width="18" height="18" rx="4" fill="${escAttr(bg)}" fill-opacity=".22" stroke="${escAttr(bg)}" stroke-opacity=".65" stroke-width="1"/><text x="10" y="14" text-anchor="middle" font-size="11" font-weight="700" font-family="system-ui,sans-serif" fill="${escAttr(bg)}">${escAttr(ch)}</text></svg>`;
    }
  }
}

export function renderBrandIconHtml(
  idOrModel: string | null | undefined,
  options?: { provider?: string | null; label?: string; size?: number; className?: string },
): string {
  const key = resolveBrandIconKey(idOrModel, options?.provider);
  const size = options?.size ?? 18;
  const cls = options?.className ? `brand-icon ${options.className}` : 'brand-icon';
  const svg = buildBrandSvg(key, options?.label, idOrModel ?? undefined);
  return `<span class="${escAttr(cls)}" data-brand="${key}" style="width:${size}px;height:${size}px">${svg}</span>`;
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

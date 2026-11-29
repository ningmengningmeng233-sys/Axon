// Crisp 16x16 vector brand icons for AI clients & model families.
// Combines 1:1 desktop app icons (Antigravity, Command Code, ZCode, Cherry Studio, Qoder, LingoHub)
// with MIT-licensed LobeHub SVG brand marks (Claude, OpenAI, Gemini, DeepSeek, Cursor, Qwen, Kimi,
// MiniMax, OpenRouter, Copilot, Windsurf, Trae, LM Studio, Ollama).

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

  // Exact or leading client ID matches first (so client rows always get their own app icon)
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

  // Fallback fuzzy match on model + provider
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
    // 1:1 Antigravity.exe icon: white squircle + smooth rainbow gravity-arch A
    case 'antigravity':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><defs><linearGradient id="ag-${n}" x1="12" y1="3" x2="12" y2="21" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#EF4444"/><stop offset="28%" stop-color="#FACC15"/><stop offset="56%" stop-color="#22C55E"/><stop offset="80%" stop-color="#06B6D4"/><stop offset="100%" stop-color="#3B82F6"/></linearGradient></defs><rect width="24" height="24" rx="6" fill="#FFFFFF"/><path d="M5.4 19.3C7.9 14.5 9.8 5.2 12 5.2s4.1 9.3 6.6 14.1c-1.8-.9-3.6-4.2-6.6-4.2s-4.8 3.3-6.6 4.2Z" fill="url(#ag-${n})"/></svg>`;

    // 1:1 Command Code official GitHub symbol.svg: black squircle + crisp white frame + ⌘ Command loop
    case 'commandcode':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect x=".75" y=".75" width="22.5" height="22.5" rx="5.5" fill="#090B10" stroke="rgba(255,255,255,.78)" stroke-width="1.3"/><path d="M8.4 6.2a2.2 2.2 0 1 0 0 4.4h7.2a2.2 2.2 0 1 0-2.2-2.2v7.2a2.2 2.2 0 1 0 2.2-2.2H8.4a2.2 2.2 0 1 0 2.2 2.2V8.4a2.2 2.2 0 0 0-2.2-2.2Z" stroke="#FFFFFF" stroke-width="1.75" stroke-linejoin="round"/></svg>`;

    // 1:1 LingoHub (智枢) signature icon: obsidian squircle + silver faceted chevron + glowing emerald diamond
    case 'lingoball':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect x=".5" y=".5" width="23" height="23" rx="6" fill="#0F141F" stroke="rgba(167,243,208,.28)"/><path d="M12 4.5 6.4 16.5h3.1l2.5-5.7 2.5 5.7h3.1L12 4.5Z" fill="#DCE6F5"/><path d="M12 4.5 14.5 16.5h3.1L12 4.5Z" fill="#8FA3BF" fill-opacity=".55"/><path d="m12 13.8 2.4 2.4-2.4 2.4-2.4-2.4 2.4-2.4Z" fill="#34D399"/></svg>`;

    // 1:1 ZCode.exe icon: jet-black squircle + razor-sharp slanted white Z with split top/bottom bars
    case 'zcode':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect x=".5" y=".5" width="23" height="23" rx="6" fill="#090B0E" stroke="rgba(255,255,255,.2)"/><path d="M5.4 6h7.8l-1.5 2.7H5.4V6Zm9.7 0h3.5l-7.5 12H7.6l7.5-12Zm-2.5 9.3h6V18h-7.5l1.5-2.7Z" fill="#FFFFFF"/></svg>`;

    // 1:1 Cherry Studio.exe icon: coral-red squircle + white double-cherry CS ribbon & V-stem
    case 'cherrystudio':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect width="24" height="24" rx="6" fill="#FF5D5D"/><path d="M10.4 4.4 12 6.3l1.9-2.2" stroke="#FFFFFF" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M10.8 11.8a3.2 3.2 0 1 0-1.1 3.7" stroke="#FFFFFF" stroke-width="2.35" stroke-linecap="round"/><path d="M14.2 15.2a3.1 3.1 0 1 0 .2-6.1c-1.8 0-2.6 1.5-2.6 3.5 0 2.3.5 5.5-2.1 5.5" stroke="#FFFFFF" stroke-width="2.35" stroke-linecap="round"/></svg>`;

    // 1:1 Qoder Launcher.exe icon: crisp white squircle + black 3D extruded rounded Q block
    case 'qoder':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect width="24" height="24" rx="6" fill="#FFFFFF"/><path d="M10.5 5.5c3.5 0 6.5 2.6 6.5 6.2v4.8c0 1.1-.8 2-1.9 2h-1.4l-1.2-1.1a5.7 5.7 0 0 1-2.5.6C6.7 18 4.8 15.5 4.8 12s2.2-6.5 5.7-6.5Zm2.5 3.3c-1.9 0-3.2 1.4-3.2 3.4 0 1.9 1.2 3.2 3.1 3.2.8 0 1.5-.2 2-.6v-2.7c0-2-1-3.3-1.9-3.3Z" fill="#111318"/></svg>`;

    // Muse Code (Meta AI): vibrant indigo-blue squircle + fluid white multi-peak M spark
    case 'muse':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><defs><linearGradient id="ms-${n}" x1="2" y1="2" x2="22" y2="22" gradientUnits="userSpaceOnUse"><stop stop-color="#3B82F6"/><stop offset="1" stop-color="#7C3AED"/></linearGradient></defs><rect width="24" height="24" rx="6" fill="url(#ms-${n})"/><path d="M4.8 16.5c1.1-5.5 2.3-8.6 3.6-8.6 1.4 0 2 5.4 3.6 5.4s2.2-5.4 3.6-5.4c1.3 0 2.5 3.1 3.6 8.6" stroke="#FFFFFF" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

    // Official LobeHub MIT Claude starburst (#D97757)
    case 'claude':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z" fill="#D97757"/></svg>`;

    // Official LobeHub MIT OpenAI blossom knot (Codex / GPT)
    case 'codex':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M9.205 8.658v-2.26c0-.19.072-.333.238-.428l4.543-2.616c.619-.357 1.356-.523 2.117-.523 2.854 0 4.662 2.212 4.662 4.566 0 .167 0 .357-.024.547l-4.71-2.759a.797.797 0 00-.856 0l-5.97 3.473zm10.609 8.8V12.06c0-.333-.143-.57-.429-.737l-5.97-3.473 1.95-1.118a.433.433 0 01.476 0l4.543 2.617c1.309.76 2.189 2.378 2.189 3.948 0 1.808-1.07 3.473-2.76 4.163zM7.802 12.703l-1.95-1.142c-.167-.095-.239-.238-.239-.428V5.899c0-2.545 1.95-4.472 4.591-4.472 1 0 1.927.333 2.712.928L8.23 5.067c-.285.166-.428.404-.428.737v6.898zM12 15.128l-2.795-1.57v-3.33L12 8.658l2.795 1.57v3.33L12 15.128zm1.796 7.23c-1 0-1.927-.332-2.712-.927l4.686-2.712c.285-.166.428-.404.428-.737v-6.898l1.974 1.142c.167.095.238.238.238.428v5.233c0 2.545-1.974 4.472-4.614 4.472zm-5.637-5.303l-4.544-2.617c-1.308-.761-2.188-2.378-2.188-3.948A4.482 4.482 0 014.21 6.327v5.423c0 .333.143.571.428.738l5.947 3.449-1.95 1.118a.432.432 0 01-.476 0zm-.262 3.9c-2.688 0-4.662-2.021-4.662-4.519 0-.19.024-.38.047-.57l4.686 2.71c.286.167.571.167.856 0l5.97-3.448v2.26c0 .19-.07.333-.237.428l-4.543 2.616c-.619.357-1.356.523-2.117.523zm5.899 2.83a5.947 5.947 0 005.827-4.756C22.287 18.339 24 15.84 24 13.296c0-1.665-.713-3.282-1.998-4.448.119-.5.19-.999.19-1.498 0-3.401-2.759-5.947-5.946-5.947-.642 0-1.26.095-1.88.31A5.962 5.962 0 0010.205 0a5.947 5.947 0 00-5.827 4.757C1.713 5.447 0 7.945 0 10.49c0 1.666.713 3.283 1.998 4.448-.119.5-.19 1-.19 1.499 0 3.401 2.759 5.946 5.946 5.946.642 0 1.26-.095 1.88-.309a5.96 5.96 0 004.162 1.713z" fill="#10A37F" fill-rule="evenodd"/></svg>`;

    // Official LobeHub MIT Google Gemini 4-point multicolor sparkle
    case 'gemini':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><defs><linearGradient id="gm-${n}" x1="3" y1="20" x2="21" y2="4" gradientUnits="userSpaceOnUse"><stop offset="0%" stop-color="#08B962"/><stop offset="35%" stop-color="#3186FF"/><stop offset="70%" stop-color="#8B5CF6"/><stop offset="100%" stop-color="#F94543"/></linearGradient></defs><path d="M20.616 10.835a14.147 14.147 0 01-4.45-3.001 14.111 14.111 0 01-3.678-6.452.503.503 0 00-.975 0 14.134 14.134 0 01-3.679 6.452 14.155 14.155 0 01-4.45 3.001c-.65.28-1.318.505-2.002.678a.502.502 0 000 .975c.684.172 1.35.397 2.002.677a14.147 14.147 0 014.45 3.001 14.112 14.112 0 013.679 6.453.502.502 0 00.975 0c.172-.685.397-1.351.677-2.003a14.145 14.145 0 013.001-4.45 14.113 14.113 0 016.453-3.678.503.503 0 000-.975 13.245 13.245 0 01-2.003-.678z" fill="url(#gm-${n})"/></svg>`;

    // Official LobeHub MIT DeepSeek blue whale
    case 'deepseek':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.156-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.093.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.217-.329.14a5.526 5.526 0 01-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 00-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.093-.432-.779-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 01-.465.137 9.597 9.597 0 00-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-1.004-1.682-.595-2.113-.926 1.096-1.296 2.746-2.642 3.392-7.003.05-.347.007-.565 0-.845-.004-.17.035-.237.23-.256a4.173 4.173 0 001.545-.475c1.396-.763 1.96-2.015 2.093-3.517.02-.23-.004-.467-.247-.588zM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.739.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.167-1.361-.802-2.5-1.86-3.301-3.307-.774-1.393-1.224-2.887-1.298-4.482-.02-.386.093-.522.477-.592a4.696 4.696 0 011.529-.039c2.132.312 3.946 1.265 5.468 2.774.868.86 1.525 1.887 2.202 2.891.72 1.066 1.494 2.082 2.48 2.914.348.292.625.514.891.677-.802.09-2.14.11-3.054-.614z" fill="#4D6BFE"/></svg>`;

    // Official LobeHub MIT Cursor isometric 3D cube
    case 'cursor':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M22.106 5.68L12.5.135a.998.998 0 00-.998 0L1.893 5.68a.84.84 0 00-.419.726v11.186c0 .3.16.577.42.727l9.607 5.547a.999.999 0 00.998 0l9.608-5.547a.84.84 0 00.42-.727V6.407a.84.84 0 00-.42-.726zm-.603 1.176L12.228 22.92c-.063.108-.228.064-.228-.061V12.34a.59.59 0 00-.295-.51l-9.11-5.26c-.107-.062-.063-.228.062-.228h18.55c.264 0 .428.286.296.514z" fill="currentColor"/></svg>`;

    // Clean Ollama llama head badge
    case 'ollama':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect width="24" height="24" rx="6" fill="#F8FAFC"/><path d="M8.3 4.2c-.8 0-1.3 1.7-1.2 4.1-1.3.9-1.9 2.3-1.6 4.1.2 1.1.7 1.9 1.2 2.4-.5 1.4-.4 3 .2 4.3h10.2c.6-1.3.7-2.9.2-4.3.5-.5 1-1.3 1.2-2.4.3-1.8-.3-3.2-1.6-4.1.1-2.4-.4-4.1-1.2-4.1-.7 0-1.3 1.2-1.5 3a5.8 5.8 0 0 0-4.4 0c-.2-1.8-.8-3-1.5-3Z" fill="#0F172A"/><circle cx="9.6" cy="11.2" r="1" fill="#F8FAFC"/><circle cx="14.4" cy="11.2" r="1" fill="#F8FAFC"/><ellipse cx="12" cy="13.8" rx="2.3" ry="1.5" fill="#F8FAFC"/><circle cx="12" cy="13.5" r=".6" fill="#0F172A"/></svg>`;

    // Official LobeHub MIT LM Studio stepped bars
    case 'lmstudio':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect width="24" height="24" rx="6" fill="#4338CA"/><path d="M4.2 5.4h11.6M7.4 9h12.4M5 12.6h12M4.2 16.2h9.4M8.8 19.6h10.6" stroke="#FFFFFF" stroke-width="2" stroke-linecap="round" stroke-opacity=".4"/><path d="M4.2 5.4h8.2M7.4 9h8.6M5 12.6h8.2M4.2 16.2h6.8M8.8 19.6h6.4" stroke="#FFFFFF" stroke-width="2" stroke-linecap="round"/></svg>`;

    // Official LobeHub MIT Qwen geometric knot
    case 'qwen':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M19.713 2.825h-5.907c0-.251-.066-.503-.196-.728L12.819.728A1.46 1.46 0 0 0 11.559 0h-1.58c-.52 0-1 .275-1.26.728l-2.42 4.19a1.45 1.45 0 0 0 0 1.453l.791 1.37c.26.448.74.727 1.26.727h11.36c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451l-.79-1.37a1.46 1.46 0 0 0-1.26-.728zM.195 9.905l2.951 5.115a1.46 1.46 0 0 0-.531.531l-.791 1.37a1.45 1.45 0 0 0 0 1.452l.79 1.37c.26.448.74.727 1.26.727h4.84c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451L5.086 7.083a1.46 1.46 0 0 0-1.26-.728h-1.58c-.52 0-1 .276-1.26.728l-.79 1.37a1.45 1.45 0 0 0 0 1.452m15.888 13.367 2.951-5.115c.217.125.469.196.728.196h1.582c.52 0 1-.275 1.26-.728l.79-1.37a1.45 1.45 0 0 0 0-1.451l-2.42-4.191a1.46 1.46 0 0 0-1.259-.728h-1.582c-.52 0-1 .276-1.259.728l-5.678 9.838a1.45 1.45 0 0 0 0 1.452l.79 1.37c.26.448.74.727 1.26.727h1.582c.52 0 1-.275 1.26-.728z" fill="#6366F1"/></svg>`;

    // Official LobeHub MIT Kimi mark
    case 'kimi':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M21.846 0a1.923 1.923 0 110 3.846H20.15a.226.226 0 01-.227-.226V1.923C19.923.861 20.784 0 21.846 0z" fill="#1783FF"/><path d="M11.065 11.199l7.257-7.2c.137-.136.06-.41-.116-.41H14.3a.164.164 0 00-.117.051l-7.82 7.756c-.122.12-.302.013-.302-.179V3.82c0-.127-.083-.23-.185-.23H3.186c-.103 0-.186.103-.186.23V19.77c0 .128.083.23.186.23h2.69c.103 0 .186-.102.186-.23v-3.25c0-.069.025-.135.069-.178l2.424-2.406a.158.158 0 01.205-.023l6.484 4.772a7.677 7.677 0 003.453 1.283c.108.012.2-.095.2-.23v-3.06c0-.117-.07-.212-.164-.227a5.028 5.028 0 01-2.027-.807l-5.613-4.064c-.117-.078-.132-.279-.028-.381z" fill="currentColor"/></svg>`;

    // Official LobeHub MIT MiniMax soundwave ribbon
    case 'minimax':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><defs><linearGradient id="mm-${n}" x1="0" y1="12" x2="24" y2="12" gradientUnits="userSpaceOnUse"><stop stop-color="#E2167E"/><stop offset="1" stop-color="#FE603C"/></linearGradient></defs><path d="M16.278 2c1.156 0 2.093.927 2.093 2.07v12.501a.74.74 0 00.744.709.74.74 0 00.743-.709V9.099a2.06 2.06 0 012.071-2.049A2.06 2.06 0 0124 9.1v6.561a.649.649 0 01-.652.645.649.649 0 01-.653-.645V9.1a.762.762 0 00-.766-.758.762.762 0 00-.766.758v7.472a2.037 2.037 0 01-2.048 2.026 2.037 2.037 0 01-2.048-2.026v-12.5a.785.785 0 00-.788-.753.785.785 0 00-.789.752l-.001 15.904A2.037 2.037 0 0113.441 22a2.037 2.037 0 01-2.048-2.026V18.04c0-.356.292-.645.652-.645.36 0 .652.289.652.645v1.934c0 .263.142.506.372.638.23.131.514.131.744 0a.734.734 0 00.372-.638V4.07c0-1.143.937-2.07 2.093-2.07zm-5.674 0c1.156 0 2.093.927 2.093 2.07v11.523a.648.648 0 01-.652.645.648.648 0 01-.652-.645V4.07a.785.785 0 00-.789-.78.785.785 0 00-.789.78v14.013a2.06 2.06 0 01-2.07 2.048 2.06 2.06 0 01-2.071-2.048V9.1a.762.762 0 00-.766-.758.762.762 0 00-.766.758v3.8a2.06 2.06 0 01-2.071 2.049A2.06 2.06 0 010 12.9v-1.378c0-.357.292-.646.652-.646.36 0 .653.29.653.646V12.9c0 .418.343.757.766.757s.766-.339.766-.757V9.099a2.06 2.06 0 012.07-2.048 2.06 2.06 0 012.071 2.048v8.984c0 .419.343.758.767.758.423 0 .766-.339.766-.758V4.07c0-1.143.937-2.07 2.093-2.07z" fill="url(#mm-${n})"/></svg>`;

    // Zhipu GLM / Z.AI crisp blue-indigo prism Z
    case 'zhipu':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><defs><linearGradient id="zp-${n}" x1="2" y1="2" x2="22" y2="22" gradientUnits="userSpaceOnUse"><stop stop-color="#3859FF"/><stop offset="1" stop-color="#6366F1"/></linearGradient></defs><rect width="24" height="24" rx="6" fill="url(#zp-${n})"/><path d="M5.6 6.4h7.5l-1.4 2.5H5.6V6.4Zm9.4 0h3.4l-7.2 11.2H7.8L15 6.4Zm-2.4 8.7h5.8v2.5h-7.2l1.4-2.5Z" fill="#FFFFFF"/></svg>`;

    // Official LobeHub MIT OpenRouter
    case 'openrouter':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M18.654 3.87a5.087 5.087 0 110 10.174L23.7 19.09c.64.641.187 1.737-.72 1.737H8.48a8.479 8.479 0 010-16.958h10.175zM8.479 7.26a5.087 5.087 0 100 10.176 5.087 5.087 0 000-10.175z" fill="#818CF8" fill-rule="evenodd"/></svg>`;

    // Official LobeHub MIT GitHub Copilot
    case 'copilot':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M19.245 5.364c1.322 1.36 1.877 3.216 2.11 5.817.622 0 1.2.135 1.592.654l.73.964c.21.278.323.61.323.955v2.62c0 .339-.173.669-.453.868C20.239 19.602 16.157 21.5 12 21.5c-4.6 0-9.205-2.583-11.547-4.258-.28-.2-.452-.53-.453-.868v-2.62c0-.345.113-.679.321-.956l.73-.963c.392-.517.974-.654 1.593-.654l.029-.297c.25-2.446.81-4.213 2.082-5.52 2.461-2.54 5.71-2.851 7.146-2.864h.198c1.436.013 4.685.323 7.146 2.864zm-7.244 4.328c-.284 0-.613.016-.962.05-.123.447-.305.85-.57 1.108-1.05 1.023-2.316 1.18-2.994 1.18-.638 0-1.306-.13-1.851-.464-.516.165-1.012.403-1.044.996a65.882 65.882 0 00-.063 2.884l-.002.48c-.002.563-.005 1.126-.013 1.69.002.326.204.63.51.765 2.482 1.102 4.83 1.657 6.99 1.657 2.156 0 4.504-.555 6.985-1.657a.854.854 0 00.51-.766c.03-1.682.006-3.372-.076-5.053-.031-.596-.528-.83-1.046-.996-.546.333-1.212.464-1.85.464-.677 0-1.942-.157-2.993-1.18-.266-.258-.447-.661-.57-1.108-.32-.032-.64-.049-.96-.05zm-2.525 4.013c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951zm5 0c.539 0 .976.426.976.95v1.753c0 .525-.437.95-.976.95a.964.964 0 01-.976-.95v-1.752c0-.525.437-.951.976-.951z" fill="currentColor" fill-rule="evenodd"/></svg>`;

    // Official LobeHub MIT Windsurf
    case 'windsurf':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path clip-rule="evenodd" fill-rule="evenodd" d="M23.78 5.004h-.228a2.187 2.187 0 00-2.18 2.196v4.912c0 .98-.804 1.775-1.76 1.775a1.818 1.818 0 01-1.472-.773L13.168 5.95a2.197 2.197 0 00-1.81-.95c-1.134 0-2.154.972-2.154 2.173v4.94c0 .98-.797 1.775-1.76 1.775-.57 0-1.136-.289-1.472-.773L.408 5.098C.282 4.918 0 5.007 0 5.228v4.284c0 .216.066.426.188.604l5.475 7.889c.324.466.8.812 1.351.938 1.377.316 2.645-.754 2.645-2.117V11.89c0-.98.787-1.775 1.76-1.775h.002c.586 0 1.135.288 1.472.773l4.972 7.163a2.15 2.15 0 001.81.95c1.158 0 2.151-.973 2.151-2.173v-4.939c0-.98.787-1.775 1.76-1.775h.194c.122 0 .22-.1.22-.222V5.225a.221.221 0 00-.22-.222z" fill="#06B6D4"/></svg>`;

    // Official LobeHub MIT Trae
    case 'trae':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M24 20.541H3.428v-3.426H0V3.4h24V20.54zM3.428 17.115h17.144V6.827H3.428v10.288zm8.573-5.196l-2.425 2.424-2.424-2.424 2.424-2.424 2.425 2.424zm6.857-.001l-2.424 2.423-2.425-2.423 2.425-2.425 2.424 2.425z" fill="#32F08C"/></svg>`;

    // OpenCode crisp geometric terminal frame
    case 'opencode':
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect x=".75" y=".75" width="22.5" height="22.5" rx="5.5" fill="#18181B" stroke="rgba(255,255,255,.22)"/><path d="M7.2 8.2 11 12l-3.8 3.8M12.5 15.8h4.5" stroke="#E4E4E7" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>`;

    // Crisp colored rounded monogram tile for any future/unlisted tool
    default: {
      const bg = getVendorColor(fallbackId);
      const ch = ((label || fallbackId || 'A').trim().replace(/[^a-zA-Z0-9\u4e00-\u9fa5]/g, '')[0] || 'A').toUpperCase();
      return `<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect width="24" height="24" rx="6" fill="${escAttr(bg)}" fill-opacity=".22" stroke="${escAttr(bg)}" stroke-opacity=".55"/><text x="12" y="16" text-anchor="middle" font-size="12.5" font-weight="700" font-family="system-ui,sans-serif" fill="${escAttr(bg)}">${escAttr(ch)}</text></svg>`;
    }
  }
}

export function renderBrandIconHtml(
  idOrModel: string | null | undefined,
  options?: { provider?: string | null; label?: string; size?: number; className?: string },
): string {
  const key = resolveBrandIconKey(idOrModel, options?.provider);
  const size = options?.size ?? 15;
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
  const size = options?.size ?? 15;
  span.className = options?.className ? `brand-icon ${options.className}` : 'brand-icon';
  span.dataset.brand = key;
  span.style.width = `${size}px`;
  span.style.height = `${size}px`;
  span.innerHTML = buildBrandSvg(key, options?.label, idOrModel ?? undefined);
  return span;
}

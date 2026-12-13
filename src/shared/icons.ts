// Unified 1.5px stroke-width SVG icon library (zero structural Emoji, theme-adaptive via currentColor).

export type IconName =
  | 'settings'
  | 'status'
  | 'tunnel'
  | 'cloud'
  | 'wechat'
  | 'gemini'
  | 'pinky'
  | 'adb'
  | 'phone'
  | 'apps'
  | 'copy'
  | 'refresh'
  | 'trash'
  | 'info'
  | 'warning'
  | 'check'
  | 'x'
  | 'bolt'
  | 'shield'
  | 'lock'
  | 'unlock'
  | 'globe'
  | 'link'
  | 'play'
  | 'stop'
  | 'disconnect'
  | 'folder'
  | 'chart'
  | 'sparkle'
  | 'terminal'
  | 'search'
  | 'star'
  | 'flame'
  | 'lightbulb'
  | 'wifi'
  | 'qr'
  | 'upload'
  | 'download'
  | 'chevronRight'
  | 'chevronDown'
  | 'external';

const SVG_NS = 'http://www.w3.org/2000/svg';

const ICON_PATHS: Readonly<Record<IconName, string>> = {
  settings:
    '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z"/>',
  status: '<path d="M3 12h4l2.5-6 5 12 2.5-6H21"/>',
  tunnel: '<circle cx="6" cy="18" r="2.5"/><circle cx="18" cy="6" r="2.5"/><path d="M8.1 16.5C11 14 13 10 15.9 7.5"/><path d="M6 15.5V9a3 3 0 0 1 3-3h6.5"/>',
  cloud: '<path d="M17.5 19H7a4.5 4.5 0 0 1-.4-8.98A6 6 0 0 1 18.2 8.5 4 4 0 0 1 17.5 19Z"/>',
  wechat: '<path d="M20 11.5c0 4.1-3.8 7.5-8.5 7.5-1.2 0-2.4-.2-3.4-.7L4 20l1.1-3.5C3.8 15.2 3 13.4 3 11.5 3 7.4 6.8 4 11.5 4S20 7.4 20 11.5Z"/><circle cx="9" cy="11" r="0.8"/><circle cx="14" cy="11" r="0.8"/>',
  gemini: '<path d="M12 2.5c1.2 5.2 4.3 8.3 9.5 9.5-5.2 1.2-8.3 4.3-9.5 9.5-1.2-5.2-4.3-8.3-9.5-9.5 5.2-1.2 8.3-4.3 9.5-9.5Z"/>',
  pinky: '<rect x="7" y="2.5" width="10" height="19" rx="2.5"/><path d="M10.5 18h3"/><path d="M4 9.5a8 8 0 0 0 0 5"/><path d="M20 9.5a8 8 0 0 1 0 5"/>',
  adb: '<rect x="6" y="7" width="12" height="11" rx="2"/><path d="M9 7V4.5"/><path d="M15 7V4.5"/><path d="M3.5 11.5H6"/><path d="M18 11.5h2.5"/><path d="M9.5 12h5"/>',
  phone: '<rect x="6.5" y="2.5" width="11" height="19" rx="2.2"/><path d="M10.5 18.2h3"/>',
  apps: '<rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/>',
  copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  refresh: '<path d="M21 12a9 9 0 0 1-15.4 6.4L3 16"/><path d="M3 20v-4h4"/><path d="M3 12a9 9 0 0 1 15.4-6.4L21 8"/><path d="M21 4v4h-4"/>',
  trash: '<path d="M3 6h18"/><path d="M8 6V4a1.5 1.5 0 0 1 1.5-1.5h5A1.5 1.5 0 0 1 16 4v2"/><path d="M19 6v13a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M10 10.5v6"/><path d="M14 10.5v6"/>',
  info: '<circle cx="12" cy="12" r="9.5"/><path d="M12 11v5"/><path d="M12 8h.01"/>',
  warning: '<path d="M10.3 3.9 2.4 17.5A1.8 1.8 0 0 0 4 20h16a1.8 1.8 0 0 0 1.6-2.5L13.7 3.9a1.9 1.9 0 0 0-3.4 0Z"/><path d="M12 9.5v4.5"/><path d="M12 17h.01"/>',
  check: '<path d="M5 12.5 9.5 17 19 7"/>',
  x: '<path d="M6 6l12 12"/><path d="M18 6 6 18"/>',
  bolt: '<path d="M13 2 4.5 13.5H12L11 22l8.5-11.5H12L13 2Z"/>',
  shield: '<path d="M12 3 4.5 6.2v5.6c0 4.8 3.2 8.9 7.5 10.2 4.3-1.3 7.5-5.4 7.5-10.2V6.2L12 3Z"/><path d="m9.2 12.2 2 2 3.8-4"/>',
  lock: '<rect x="4.5" y="10.5" width="15" height="10" rx="2"/><path d="M8 10.5V7a4 4 0 0 1 8 0v3.5"/>',
  unlock: '<rect x="4.5" y="10.5" width="15" height="10" rx="2"/><path d="M8 10.5V7a4 4 0 0 1 7.6-1.7"/>',
  globe: '<circle cx="12" cy="12" r="9.5"/><path d="M2.8 12h18.4"/><path d="M12 2.5c2.6 2.6 4 6 4 9.5s-1.4 6.9-4 9.5c-2.6-2.6-4-6-4-9.5s1.4-6.9 4-9.5Z"/>',
  link: '<path d="M10 13.5a4.5 4.5 0 0 0 6.4 0l2.8-2.8a4.5 4.5 0 0 0-6.4-6.4l-1.5 1.5"/><path d="M14 10.5a4.5 4.5 0 0 0-6.4 0l-2.8 2.8a4.5 4.5 0 0 0 6.4 6.4l1.5-1.5"/>',
  play: '<polygon points="7 5 19 12 7 19 7 5"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2"/>',
  disconnect: '<path d="M18.36 6.64a9 9 0 1 1-12.73 0"/><path d="M12 2v10"/>',
  folder: '<path d="M3 6.5a2 2 0 0 1 2-2h4.2l2 2.2H19a2 2 0 0 1 2 2V18a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6.5Z"/>',
  chart: '<path d="M4 19.5h16"/><path d="M7.5 16v-4.5"/><path d="M12 16V8"/><path d="M16.5 16v-6.5"/>',
  sparkle: '<path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3Z"/>',
  terminal: '<rect x="3" y="4.5" width="18" height="15" rx="2.2"/><path d="m7.5 9.5 3 2.5-3 2.5"/><path d="M12.5 14.5h4"/>',
  search: '<circle cx="11" cy="11" r="6.8"/><path d="m20 20-4.2-4.2"/>',
  star: '<path d="m12 3.2 2.7 5.5 6 .9-4.4 4.2 1 6-5.3-2.8-5.3 2.8 1-6L3.3 9.6l6-.9L12 3.2Z"/>',
  flame: '<path d="M12.2 2.8c.4 3.4-2.1 5.1-2.1 7.6 0 1.4 1 2.4 2.2 2.4 1.5 0 2.5-1.2 2.5-2.9 2.3 1.7 3.7 4 3.7 6.3A6.5 6.5 0 0 1 5.5 16c0-3.2 2-6.1 4.8-8.2.9-.7 1.7-2.4 1.9-5Z"/>',
  lightbulb: '<path d="M9 18h6"/><path d="M10 21h4"/><path d="M15.5 14.5c.8-1 1.5-2.1 1.5-4a5 5 0 1 0-10 0c0 1.9.7 3 1.5 4 .5.6.8 1.2.9 2h5.2c.1-.8.4-1.4.9-2Z"/>',
  wifi: '<path d="M5 12.6a10 10 0 0 1 14 0"/><path d="M8.5 16a5.2 5.2 0 0 1 7 0"/><path d="M12 19.5h.01"/>',
  qr: '<rect x="3.5" y="3.5" width="6" height="6" rx="1"/><rect x="14.5" y="3.5" width="6" height="6" rx="1"/><rect x="3.5" y="14.5" width="6" height="6" rx="1"/><path d="M14.5 14.5h2.5v2.5h-2.5z"/><path d="M18.5 14.5h2v6h-6v-2"/>',
  upload: '<path d="M12 16V4"/><path d="m7.5 8.5 4.5-4.5 4.5 4.5"/><path d="M4 17.5v1.5a1.5 1.5 0 0 0 1.5 1.5h13a1.5 1.5 0 0 0 1.5-1.5v-1.5"/>',
  download: '<path d="M12 4v12"/><path d="m7.5 11.5 4.5 4.5 4.5-4.5"/><path d="M4 17.5v1.5a1.5 1.5 0 0 0 1.5 1.5h13a1.5 1.5 0 0 0 1.5-1.5v-1.5"/>',
  chevronRight: '<path d="m9 6 6 6-6 6"/>',
  chevronDown: '<path d="m6 9 6 6 6-6"/>',
  external: '<path d="M14 4.5h5.5V10"/><path d="M10 14 19.5 4.5"/><path d="M19 14v4.5a1.5 1.5 0 0 1-1.5 1.5h-12A1.5 1.5 0 0 1 4 18.5v-12A1.5 1.5 0 0 1 5.5 5H10"/>',
};

function escapeAttr(val: string): string {
  return val.replace(/[&"'<>]/g, (ch) =>
    ch === '&' ? '&amp;' : ch === '"' ? '&quot;' : ch === "'" ? '&#39;' : ch === '<' ? '&lt;' : '&gt;',
  );
}

export function renderIcon(
  name: IconName,
  opts: { size?: number; label?: string; className?: string } = {},
): SVGSVGElement {
  const size = Math.max(10, Math.min(64, Math.round(opts.size ?? 16)));
  const svg = document.createElementNS(SVG_NS, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('width', String(size));
  svg.setAttribute('height', String(size));
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.5');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');
  if (opts.className) {
    svg.setAttribute('class', `lg-icon ${opts.className}`);
  } else {
    svg.setAttribute('class', 'lg-icon');
  }
  const label = opts.label?.trim();
  if (label) {
    svg.setAttribute('role', 'img');
    svg.setAttribute('aria-label', label);
  } else {
    svg.setAttribute('aria-hidden', 'true');
  }
  svg.innerHTML = ICON_PATHS[name] ?? ICON_PATHS.info;
  return svg;
}

export function renderIconHtml(
  name: IconName,
  opts: { size?: number; label?: string; className?: string } = {},
): string {
  const size = Math.max(10, Math.min(64, Math.round(opts.size ?? 16)));
  const cls = opts.className ? `lg-icon ${escapeAttr(opts.className)}` : 'lg-icon';
  const label = opts.label?.trim();
  const a11y = label ? `role="img" aria-label="${escapeAttr(label)}"` : 'aria-hidden="true"';
  const body = ICON_PATHS[name] ?? ICON_PATHS.info;
  return `<svg class="${cls}" viewBox="0 0 24 24" width="${size}" height="${size}" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" ${a11y}>${body}</svg>`;
}

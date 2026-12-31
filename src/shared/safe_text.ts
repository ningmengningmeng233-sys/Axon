// Shared plain-text Unicode Cc/Cf/Zl/Zp invisible/bidi marker scanner & DOM safe renderer.
// Pure TypeScript, zero `any`, Node v24 strip-only compatible.

export type InvisibleUnicodeCategory = 'Cc' | 'Cf' | 'Zl' | 'Zp';

export interface InvisibleUnicodeHit {
  index: number;
  line: number;
  column: number;
  codePoint: number;
  category: InvisibleUnicodeCategory;
  marker: string;
}

const FORBIDDEN_RANGES: ReadonlyArray<readonly [number, number, InvisibleUnicodeCategory]> = [
  [0x0000, 0x001f, 'Cc'],
  [0x007f, 0x009f, 'Cc'],
  [0x00ad, 0x00ad, 'Cf'],
  [0x0600, 0x0605, 'Cf'],
  [0x061c, 0x061c, 'Cf'],
  [0x06dd, 0x06dd, 'Cf'],
  [0x070f, 0x070f, 'Cf'],
  [0x0890, 0x0891, 'Cf'],
  [0x08e2, 0x08e2, 'Cf'],
  [0x180e, 0x180e, 'Cf'],
  [0x200b, 0x200f, 'Cf'],
  [0x2028, 0x2028, 'Zl'],
  [0x2029, 0x2029, 'Zp'],
  [0x202a, 0x202e, 'Cf'],
  [0x2060, 0x2064, 'Cf'],
  [0x2066, 0x206f, 'Cf'],
  [0xfeff, 0xfeff, 'Cf'],
  [0xfff9, 0xfffb, 'Cf'],
  [0x110bd, 0x110bd, 'Cf'],
  [0x110cd, 0x110cd, 'Cf'],
  [0x13430, 0x1343f, 'Cf'],
  [0x1bca0, 0x1bca3, 'Cf'],
  [0x1d173, 0x1d17a, 'Cf'],
  [0xe0001, 0xe0001, 'Cf'],
  [0xe0020, 0xe007f, 'Cf'],
];

const SHORT_NAMES: Readonly<Record<number, string>> = {
  0x00ad: 'SHY',
  0x061c: 'ALM',
  0x200b: 'ZWSP',
  0x200c: 'ZWNJ',
  0x200d: 'ZWJ',
  0x200e: 'LRM',
  0x200f: 'RLM',
  0x2028: 'LS',
  0x2029: 'PS',
  0x202a: 'LRE',
  0x202b: 'RLE',
  0x202c: 'PDF',
  0x202d: 'LRO',
  0x202e: 'RLO',
  0x2060: 'WJ',
  0x2066: 'LRI',
  0x2067: 'RLI',
  0x2068: 'FSI',
  0x2069: 'PDI',
  0xfeff: 'BOM',
};

const utf8Encoder = new TextEncoder();

export function utf8ByteLength(text: string): number {
  return utf8Encoder.encode(text).length;
}

export function classifyInvisibleUnicode(cp: number): InvisibleUnicodeCategory | null {
  let lo = 0;
  let hi = FORBIDDEN_RANGES.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const [start, end, cat] = FORBIDDEN_RANGES[mid];
    if (cp < start) hi = mid - 1;
    else if (cp > end) lo = mid + 1;
    else return cat;
  }
  return null;
}

export function formatInvisibleMarker(cp: number): string {
  const hex = cp.toString(16).toUpperCase().padStart(4, '0');
  const tag = SHORT_NAMES[cp];
  return tag ? `[U+${hex} ${tag}]` : `[U+${hex}]`;
}

/**
 * Scan plain text for invisible/control/bidi Unicode characters (Cc/Cf/Zl/Zp).
 * Ordinary tabs (\t), LF (\n), and CR (\r) are permitted by default.
 */
export function scanInvisibleUnicode(
  input: string,
  opts: { allowTabAndNewlines?: boolean; maxHits?: number } = {},
): { total: number; hits: InvisibleUnicodeHit[] } {
  const allowWs = opts.allowTabAndNewlines ?? true;
  const maxHits = opts.maxHits ?? 64;
  const hits: InvisibleUnicodeHit[] = [];
  let total = 0;
  let line = 1;
  let column = 1;

  for (let i = 0; i < input.length; ) {
    const cp = input.codePointAt(i);
    if (cp === undefined) break;
    const step = cp > 0xffff ? 2 : 1;

    if (cp === 0x0a) {
      if (!allowWs) {
        total += 1;
        if (hits.length < maxHits) {
          hits.push({ index: i, line, column, codePoint: cp, category: 'Cc', marker: formatInvisibleMarker(cp) });
        }
      }
      line += 1;
      column = 1;
      i += step;
      continue;
    }

    if (!(allowWs && (cp === 0x09 || cp === 0x0d))) {
      const cat = classifyInvisibleUnicode(cp);
      if (cat) {
        total += 1;
        if (hits.length < maxHits) {
          hits.push({
            index: i,
            line,
            column,
            codePoint: cp,
            category: cat,
            marker: formatInvisibleMarker(cp),
          });
        }
      }
    }

    column += 1;
    i += step;
  }

  return { total, hits };
}

/** Render plain text into a DOM element while visibly marking Cc/Cf/Zl/Zp invisible characters. */
export function renderSafePlainText(target: HTMLElement, text: string): boolean {
  target.replaceChildren();
  let buf = '';
  let hasMarkers = false;

  const flush = () => {
    if (!buf) return;
    target.append(document.createTextNode(buf));
    buf = '';
  };

  for (let i = 0; i < text.length; ) {
    const cp = text.codePointAt(i);
    if (cp === undefined) break;
    const step = cp > 0xffff ? 2 : 1;
    if (cp !== 0x09 && cp !== 0x0a && cp !== 0x0d && classifyInvisibleUnicode(cp)) {
      flush();
      hasMarkers = true;
      const mark = document.createElement('span');
      mark.className = 'ar-uc-mark';
      mark.setAttribute('data-i18n-skip', '1');
      mark.textContent = formatInvisibleMarker(cp);
      target.append(mark);
    } else {
      buf += text.slice(i, i + step);
    }
    i += step;
  }
  flush();
  return hasMarkers;
}

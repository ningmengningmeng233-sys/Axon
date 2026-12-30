// Adapted from rein1t/agy-agent-team (MIT)
import { parseUnifiedDiffLines } from './diff.ts';

export type DiffViewState = 'loading' | 'empty' | 'error' | 'normal';
export type DiffFileStatus = 'M' | 'A' | 'D' | 'R' | '??';
export type DiffLineKind = 'add' | 'delete' | 'context' | 'hunk' | 'meta' | 'binary';

export interface DiffParsedLine {
  kind: DiffLineKind;
  text: string;
  oldNum?: number;
  newNum?: number;
}

export interface DiffFilePatch {
  path: string;
  status: DiffFileStatus;
  lines: DiffParsedLine[];
  additions: number;
  deletions: number;
}

export interface DiffParseResult {
  state: 'empty' | 'error' | 'normal';
  files: DiffFilePatch[];
  totalAdditions: number;
  totalDeletions: number;
  rawText: string;
}

export interface DiffViewOptions {
  state?: DiffViewState;
  defaultPath?: string;
  errorMessage?: string;
  truncated?: boolean;
  defaultExpanded?: boolean;
  renderSafeText?: (target: HTMLElement, text: string) => boolean;
  onMarkersDetected?: (hasMarkers: boolean) => void;
}

export interface DiffViewHandle {
  element: HTMLElement;
  state: DiffViewState;
  files: DiffFilePatch[];
  hasMarkers: boolean;
  setAllExpanded: (open: boolean) => void;
  destroy: () => void;
}

const CONTROL_OCTAL_MAP: Readonly<Record<string, string>> = {
  a: '\u0007',
  b: '\b',
  f: '\f',
  n: '\n',
  r: '\r',
  t: '\t',
  v: '\v',
};

const utf8Decoder = new TextDecoder();

/** Unquote Git octal UTF-8 or backslash-escaped file paths from diff headers. */
export function unquoteGitPath(rawPath: string): string {
  if (!rawPath.startsWith('"') || !rawPath.endsWith('"') || rawPath.length < 2) {
    return rawPath;
  }
  return rawPath.slice(1, -1).replace(/(?:\\[0-7]{3})+|\\[\\"abfnrtv]/gu, (escaped) => {
    if (escaped.length > 2) {
      const bytes = escaped
        .slice(1)
        .split('\\')
        .map((octal) => Number.parseInt(octal, 8));
      return utf8Decoder.decode(Uint8Array.from(bytes));
    }
    return CONTROL_OCTAL_MAP[escaped.slice(1)] ?? escaped.slice(1);
  });
}

/** Extract destination file path from a `diff --git a/... b/...` header line. */
export function extractDiffHeaderPath(header: string): string {
  if (!header.startsWith('diff --git ')) return '';
  const pair = header.slice(11);
  const midpoint = (pair.length - 1) / 2;
  if (
    Number.isInteger(midpoint) &&
    pair.startsWith('a/') &&
    pair.slice(midpoint) === ` b/${pair.slice(2, midpoint)}`
  ) {
    return pair.slice(2, midpoint);
  }
  const match = /^(?:"a\/(?:[^"\\]|\\.)*"|a\/.+?) ("b\/(?:[^"\\]|\\.)*"|b\/.+)$/u.exec(pair);
  return match?.[1] ? unquoteGitPath(match[1]).slice(2) : '';
}

function stripDiffPrefix(raw: string): string {
  if (raw.startsWith('a/') || raw.startsWith('b/')) return raw.slice(2);
  return raw;
}

function parseHeaderPathLine(line: string): string {
  const rest = line.slice(4).split('\t', 1)[0]?.trim() ?? '';
  if (!rest || rest === '/dev/null') return '';
  return stripDiffPrefix(unquoteGitPath(rest));
}

function isSimpleDiffBody(lines: ReadonlyArray<string>): boolean {
  let hasChange = false;
  let allDiffLike = true;
  for (const line of lines) {
    if (line === '') continue;
    if (
      line.startsWith('@@') ||
      line.startsWith('+') ||
      line.startsWith('-') ||
      line.startsWith(' ') ||
      line === '\\ No newline at end of file'
    ) {
      if (line.startsWith('+') || line.startsWith('-') || line.startsWith('@@')) {
        hasChange = true;
      }
      continue;
    }
    allDiffLike = false;
    break;
  }
  return hasChange && allDiffLike;
}

function sumTotals(files: ReadonlyArray<DiffFilePatch>): { totalAdditions: number; totalDeletions: number } {
  let totalAdditions = 0;
  let totalDeletions = 0;
  for (const f of files) {
    totalAdditions += f.additions;
    totalDeletions += f.deletions;
  }
  return { totalAdditions, totalDeletions };
}

/** Parse full multi-file git diffs, single-file diffs, or compact hunk snippets cleanly. */
export function parseDiffPatch(rawPatch: string, defaultPath = '改动对比'): DiffParseResult {
  const normalized = rawPatch.replace(/\r\n/g, '\n');
  if (!normalized.trim()) {
    return { state: 'empty', files: [], totalAdditions: 0, totalDeletions: 0, rawText: rawPatch };
  }

  const input = normalized.split('\n');
  const hasGitHeader = input.some((l) => l.startsWith('diff --git '));
  const hasFilePairHeader = input.some((l) => l.startsWith('--- ')) && input.some((l) => l.startsWith('+++ '));
  const hasHunkHeader = input.some((l) => /^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/u.test(l));

  if (!hasGitHeader && !hasFilePairHeader && !hasHunkHeader) {
    if (isSimpleDiffBody(input)) {
      const simpleLines = parseUnifiedDiffLines(normalized);
      let additions = 0;
      let deletions = 0;
      const lines: DiffParsedLine[] = simpleLines.map((l) => {
        if (l.kind === 'add') {
          additions += 1;
          return { kind: 'add', text: l.text.slice(1) };
        }
        if (l.kind === 'del') {
          deletions += 1;
          return { kind: 'delete', text: l.text.slice(1) };
        }
        if (l.kind === 'hunk') {
          return { kind: 'hunk', text: l.text };
        }
        return { kind: 'context', text: l.text.startsWith(' ') ? l.text.slice(1) : l.text };
      });
      return {
        state: 'normal',
        files: [{ path: defaultPath, status: 'M', lines, additions, deletions }],
        totalAdditions: additions,
        totalDeletions: deletions,
        rawText: rawPatch,
      };
    }
    return { state: 'error', files: [], totalAdditions: 0, totalDeletions: 0, rawText: rawPatch };
  }

  const files: DiffFilePatch[] = [];
  let current: DiffFilePatch | null = null;
  let malformed = false;
  let oldNum = 0;
  let newNum = 0;
  let oldLeft = 0;
  let newLeft = 0;
  let seenHunk = false;
  let binary = false;
  let pendingOldPath = '';

  const ensureCurrent = (fallbackPath: string): DiffFilePatch => {
    if (!current) {
      current = { path: fallbackPath, status: 'M', lines: [], additions: 0, deletions: 0 };
      files.push(current);
    }
    return current;
  };

  for (const rawLine of input) {
    const line = rawLine.endsWith('\r') ? rawLine.slice(0, -1) : rawLine;
    if (line.startsWith('diff --git ')) {
      const parsedPath = extractDiffHeaderPath(line);
      if (!parsedPath) {
        malformed = true;
        current = null;
      } else {
        current = { path: parsedPath, status: 'M', lines: [], additions: 0, deletions: 0 };
        files.push(current);
      }
      oldLeft = 0;
      newLeft = 0;
      seenHunk = false;
      binary = false;
      pendingOldPath = '';
      continue;
    }

    if (!current && !hasGitHeader && (line.startsWith('--- ') || line.startsWith('+++ ') || line.startsWith('@@ '))) {
      ensureCurrent(defaultPath);
    }

    if (!current) {
      if (line.trim()) malformed = true;
      continue;
    }

    if (binary) continue;

    const hunk = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/u.exec(line);
    if (hunk) {
      seenHunk = true;
      oldNum = Number(hunk[1]);
      oldLeft = Number(hunk[2] ?? 1);
      newNum = Number(hunk[3]);
      newLeft = Number(hunk[4] ?? 1);
      current.lines.push({ kind: 'hunk', text: line });
      continue;
    }

    if (seenHunk) {
      if (line.startsWith(' ')) {
        const useOld = oldLeft > 0 ? oldNum++ : undefined;
        const useNew = newLeft > 0 ? newNum++ : undefined;
        if (oldLeft > 0) oldLeft -= 1;
        if (newLeft > 0) newLeft -= 1;
        current.lines.push({ kind: 'context', text: line.slice(1), oldNum: useOld, newNum: useNew });
      } else if (line.startsWith('-')) {
        const useOld = oldLeft > 0 ? oldNum++ : oldNum++;
        if (oldLeft > 0) oldLeft -= 1;
        current.deletions += 1;
        current.lines.push({ kind: 'delete', text: line.slice(1), oldNum: useOld });
      } else if (line.startsWith('+')) {
        const useNew = newLeft > 0 ? newNum++ : newNum++;
        if (newLeft > 0) newLeft -= 1;
        current.additions += 1;
        current.lines.push({ kind: 'add', text: line.slice(1), newNum: useNew });
      } else if (line === '\\ No newline at end of file') {
        current.lines.push({ kind: 'meta', text: line });
      } else if (oldLeft === 0 && newLeft === 0 && (line.startsWith('--- a/') || line === '--- /dev/null')) {
        // Handle concatenated headerless multi-file unified diffs
        seenHunk = false;
        pendingOldPath = parseHeaderPathLine(line);
        current = { path: pendingOldPath || defaultPath, status: 'M', lines: [], additions: 0, deletions: 0 };
        files.push(current);
        if (line === '--- /dev/null') current.status = 'A';
      } else if (line !== '') {
        current.lines.push({ kind: 'meta', text: line });
      }
      continue;
    }

    if (line.startsWith('new file mode ') || line === '--- /dev/null') {
      current.status = 'A';
    } else if (line.startsWith('deleted file mode ') || line === '+++ /dev/null') {
      current.status = 'D';
    } else if (line.startsWith('rename from ') || line.startsWith('rename to ')) {
      current.status = 'R';
      if (line.startsWith('rename to ')) {
        const nextPath = unquoteGitPath(line.slice(10).trim());
        if (nextPath) current.path = nextPath;
      }
    } else if (line.startsWith('--- ')) {
      pendingOldPath = parseHeaderPathLine(line);
      if (pendingOldPath && !hasGitHeader) current.path = pendingOldPath;
    } else if (line.startsWith('+++ ')) {
      const nextPath = parseHeaderPathLine(line);
      if (nextPath && !hasGitHeader) current.path = nextPath;
      else if (nextPath && current.status === 'A') current.path = nextPath;
    } else if (line.startsWith('Binary files ') || line === 'GIT binary patch') {
      current.lines.push({ kind: 'binary', text: '二进制文件变更（不展示文本内容）' });
      binary = true;
    } else if (line && !line.startsWith('index ')) {
      current.lines.push({ kind: 'meta', text: line });
    }
  }

  if (files.length === 0 || (malformed && files.every((f) => f.lines.length === 0))) {
    return { state: 'error', files: [], totalAdditions: 0, totalDeletions: 0, rawText: rawPatch };
  }

  const { totalAdditions, totalDeletions } = sumTotals(files);
  return { state: 'normal', files, totalAdditions, totalDeletions, rawText: rawPatch };
}

function makeEl<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

const STATUS_TITLES: Readonly<Record<DiffFileStatus, string>> = {
  M: '已修改',
  A: '新增文件',
  D: '已删除',
  R: '重命名',
  '??': '未跟踪',
};

let nextDiffViewSeq = 0;

/** Build a zero-framework collapsible multi-file unified diff view using host CSS tokens. */
export function createDiffView(rawPatch: string, options: DiffViewOptions = {}): DiffViewHandle {
  const parsed = parseDiffPatch(rawPatch, options.defaultPath ?? '改动对比');
  const resolvedState: DiffViewState = options.state ?? parsed.state;
  const viewId = ++nextDiffViewSeq;

  const root = makeEl('section', 'diff-view diff-scroll');
  root.dataset.diffState = resolvedState;
  root.dataset.diffWrap = 'false';
  root.setAttribute('aria-label', '改动对比');

  let hasMarkers = false;
  const renderText = (target: HTMLElement, value: string): boolean => {
    if (options.renderSafeText) {
      const hit = options.renderSafeText(target, value);
      if (hit) hasMarkers = true;
      return hit;
    }
    target.textContent = value;
    return false;
  };

  const cardControllers: Array<{ setOpen: (open: boolean) => void }> = [];

  if (resolvedState === 'loading') {
    root.setAttribute('aria-busy', 'true');
    const box = makeEl('div', 'diff-state-box diff-state-loading');
    box.setAttribute('role', 'status');
    box.append(makeEl('span', 'diff-state-label', '正在加载改动对比…'));
    for (let i = 0; i < 3; i += 1) {
      box.append(makeEl('div', 'diff-skeleton-line'));
    }
    root.append(box);
  } else if (resolvedState === 'empty') {
    const box = makeEl('div', 'diff-state-box diff-state-empty');
    box.setAttribute('role', 'status');
    box.append(makeEl('span', 'diff-state-label', '暂无代码变更'));
    root.append(box);
  } else if (resolvedState === 'error') {
    const box = makeEl('div', 'diff-state-box diff-state-error');
    box.setAttribute('role', 'alert');
    box.append(
      makeEl(
        'div',
        'diff-state-label',
        options.errorMessage || '差异格式解析异常，已回退为纯文本安全展示',
      ),
    );
    const pre = makeEl('pre', 'diff-fallback-pre');
    renderText(pre, rawPatch);
    box.append(pre);
    root.append(box);
  } else {
    const overview = makeEl('div', 'diff-overview');
    const stats = makeEl('div', 'diff-overview-stats');
    const filesChip = makeEl('span', 'diff-stat-item');
    filesChip.append(
      makeEl('span', 'diff-stat-label', '文件'),
      makeEl('strong', 'diff-stat-value', String(parsed.files.length)),
    );
    const addChip = makeEl('span', 'diff-stat-item diff-stat-add', `+${parsed.totalAdditions}`);
    const delChip = makeEl('span', 'diff-stat-item diff-stat-del', `−${parsed.totalDeletions}`);
    stats.append(filesChip, addChip, delChip);

    const toolbar = makeEl('div', 'diff-toolbar');
    toolbar.setAttribute('role', 'group');
    toolbar.setAttribute('aria-label', '差异视图操作');

    const wrapBtn = makeEl('button', 'diff-action-btn', '自动换行');
    wrapBtn.type = 'button';
    wrapBtn.dataset.diffAction = 'toggle-wrap';
    wrapBtn.setAttribute('aria-pressed', 'false');
    wrapBtn.addEventListener('click', () => {
      const nextWrap = root.dataset.diffWrap !== 'true';
      root.dataset.diffWrap = String(nextWrap);
      wrapBtn.setAttribute('aria-pressed', String(nextWrap));
      root.classList.toggle('diff-wrap', nextWrap);
      root.classList.toggle('diff-scroll', !nextWrap);
    });
    toolbar.append(wrapBtn);

    if (parsed.files.length > 1) {
      const expandAllBtn = makeEl('button', 'diff-action-btn', '全部展开');
      expandAllBtn.type = 'button';
      expandAllBtn.dataset.diffAction = 'expand-all';
      expandAllBtn.addEventListener('click', () => {
        for (const c of cardControllers) c.setOpen(true);
      });
      const collapseAllBtn = makeEl('button', 'diff-action-btn', '全部折叠');
      collapseAllBtn.type = 'button';
      collapseAllBtn.dataset.diffAction = 'collapse-all';
      collapseAllBtn.addEventListener('click', () => {
        for (const c of cardControllers) c.setOpen(false);
      });
      toolbar.append(expandAllBtn, collapseAllBtn);
    }

    overview.append(stats, toolbar);
    if (options.truncated) {
      overview.append(makeEl('p', 'diff-truncated-note', '变更内容较长，仅展示前段预览'));
    }
    root.append(overview);

    const filesWrap = makeEl('div', 'diff-files');
    const defaultOpenAll = options.defaultExpanded ?? parsed.files.length <= 3;

    parsed.files.forEach((file, idx) => {
      const card = makeEl('article', 'diff-file-card');
      card.dataset.filePath = file.path;
      card.dataset.diffStatus = file.status;

      const bodyId = `diff-v${viewId}-f${idx}-body`;
      const header = makeEl('div', 'diff-file-header');
      const toggleBtn = makeEl('button', 'diff-file-toggle');
      toggleBtn.type = 'button';
      toggleBtn.dataset.diffAction = 'toggle-file';
      toggleBtn.setAttribute('aria-controls', bodyId);

      const chevron = makeEl('span', 'diff-file-chevron', '▾');
      chevron.setAttribute('aria-hidden', 'true');

      const statusBadge = makeEl('span', 'diff-file-status', file.status);
      statusBadge.dataset.diffStatus = file.status;
      statusBadge.title = STATUS_TITLES[file.status];

      const pathEl = makeEl('span', 'diff-file-path');
      let fileHasMarkers = renderText(pathEl, file.path);

      const countsEl = makeEl('span', 'diff-file-counts');
      countsEl.append(
        makeEl('span', 'diff-file-additions', `+${file.additions}`),
        makeEl('span', 'diff-file-deletions', `−${file.deletions}`),
      );

      toggleBtn.append(chevron, statusBadge, pathEl, countsEl);
      header.append(toggleBtn);

      const body = makeEl('div', 'diff-file-body');
      body.id = bodyId;

      const linesWrap = makeEl('div', 'diff-file-lines');
      linesWrap.setAttribute('role', 'region');
      linesWrap.setAttribute('aria-label', `文件差异 ${file.path}`);

      if (file.lines.length === 0) {
        linesWrap.append(makeEl('div', 'diff-empty-file', '无文本差异内容'));
      } else {
        for (const line of file.lines) {
          const row = makeEl('div', `diff-line diff-line-${line.kind}`);
          row.dataset.diffKind = line.kind;
          const signChar = line.kind === 'add' ? '+' : line.kind === 'delete' ? '−' : '';
          const codeEl = makeEl('code', 'diff-line-code');
          if (renderText(codeEl, line.text)) {
            fileHasMarkers = true;
          }
          row.append(
            makeEl('span', 'diff-old-line-number', line.oldNum !== undefined ? String(line.oldNum) : ''),
            makeEl('span', 'diff-new-line-number', line.newNum !== undefined ? String(line.newNum) : ''),
            makeEl('span', 'diff-line-sign', signChar),
            codeEl,
          );
          linesWrap.append(row);
        }
      }

      body.append(linesWrap);
      card.append(header, body);
      filesWrap.append(card);

      const setOpen = (open: boolean): void => {
        body.hidden = !open;
        chevron.textContent = open ? '▾' : '▸';
        toggleBtn.setAttribute('aria-expanded', String(open));
        card.classList.toggle('is-collapsed', !open);
      };

      // Always keep files containing forbidden Unicode markers expanded for safety review.
      setOpen(fileHasMarkers || defaultOpenAll);
      toggleBtn.addEventListener('click', () => setOpen(body.hidden));
      cardControllers.push({ setOpen });
    });

    root.append(filesWrap);
  }

  options.onMarkersDetected?.(hasMarkers);

  return {
    element: root,
    state: resolvedState,
    files: parsed.files,
    hasMarkers,
    setAllExpanded: (open: boolean) => {
      for (const c of cardControllers) c.setOpen(open);
    },
    destroy: () => {
      cardControllers.length = 0;
      root.replaceChildren();
    },
  };
}

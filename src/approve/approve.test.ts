import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  classifyForbiddenUnicode,
  createApproveSubmitGuard,
  findForbiddenUnicode,
  isAbsoluteRedlineApproval,
  MAX_COMMAND_UTF8_BYTES,
  renderSafePreviewSegments,
  resolveApprovalActionButtons,
  resolveApproveKeyAction,
  resolveApproveSubmission,
  resolveCommandEdit,
  UNICODE_TABLE_VERSION,
  validateCommandInput,
} from './main.ts';
import { createDiffView, parseDiffPatch, unquoteGitPath } from '../shared/diff_view.ts';
import type { ApprovalRequestPayload } from '../shared/ipc.ts';

function makeReq(overrides: Partial<ApprovalRequestPayload> = {}): ApprovalRequestPayload {
  return {
    id: 'req-1',
    workspace_id: 'ws-1',
    kind: 'FileWrite',
    risk_level: 'Yellow',
    title: '修改文件',
    detail: 'src/app.ts',
    diff_preview: null,
    allow_session_grant: true,
    allow_similar_prefix: null,
    timeout_secs: 45,
    editable_command: null,
    ai_reason: '更新功能',
    verified_facts: null,
    ...overrides,
  };
}

test('resolveApprovalActionButtons exposes 3 buttons for non-redline file writes and safe similar commands, and strictly 2 buttons for interpreters/redlines', () => {
  // Normal file write -> trust_workspace (3 buttons)
  const fileBtns = resolveApprovalActionButtons(makeReq({ kind: 'FileWrite', risk_level: 'Yellow', allow_session_grant: true }), null);
  assert.equal(fileBtns.mode, 'trust_workspace');
  assert.equal(fileBtns.showTrustWorkspace, true);
  assert.equal(fileBtns.showSimilarCommand, false);

  // Safe 2-word command with allow_similar_prefix -> allow_similar (3 buttons)
  const safeCmdBtns = resolveApprovalActionButtons(
    makeReq({
      kind: { Command: 'Yellow' },
      risk_level: 'Yellow',
      allow_session_grant: true,
      allow_similar_prefix: 'npm test',
      editable_command: 'npm test',
    }),
    null,
  );
  assert.equal(safeCmdBtns.mode, 'allow_similar');
  assert.equal(safeCmdBtns.showSimilarCommand, true);
  assert.equal(safeCmdBtns.showTrustWorkspace, false);
  assert.equal(safeCmdBtns.similarPrefix, 'npm test');

  // Interpreter / compound / npm run command (no safe prefix) -> strictly 2 buttons (NEVER falls back to folder trust)
  const unsafeCmdBtns = resolveApprovalActionButtons(
    makeReq({
      kind: { Command: 'Yellow' },
      risk_level: 'Yellow',
      allow_session_grant: true,
      allow_similar_prefix: null,
      editable_command: 'python a.py',
    }),
    null,
  );
  assert.equal(unsafeCmdBtns.mode, 'none');
  assert.equal(unsafeCmdBtns.showTrustWorkspace, false);
  assert.equal(unsafeCmdBtns.showSimilarCommand, false);

  // Edited command -> strictly 2 buttons
  const editedBtns = resolveApprovalActionButtons(
    makeReq({
      kind: { Command: 'Yellow' },
      allow_similar_prefix: 'npm test',
      editable_command: 'npm test',
    }),
    'npm test -- --watch',
  );
  assert.equal(editedBtns.mode, 'none');

  // Hard redlines: Red risk, OAuthPairing, WindowScreenshot, ScriptWrite, PhoneSensitive -> strictly 2 buttons
  for (const req of [
    makeReq({ risk_level: 'Red', kind: 'Delete', allow_session_grant: true }),
    makeReq({ kind: 'OAuthPairing', risk_level: 'Yellow', allow_session_grant: true }),
    makeReq({ kind: 'WindowScreenshot', risk_level: 'Yellow', allow_session_grant: true }),
    makeReq({ kind: 'ScriptWrite', risk_level: 'Yellow', allow_session_grant: true }),
    makeReq({ kind: { PhoneSensitive: 'sms' }, risk_level: 'Yellow', allow_session_grant: true }),
  ]) {
    const res = resolveApprovalActionButtons(req, null);
    assert.equal(res.mode, 'none');
    assert.equal(res.showTrustWorkspace, false);
    assert.equal(res.showSimilarCommand, false);
  }
});

test('resolveApproveKeyAction does not deny when Escape is pressed inside editable textarea', () => {
  assert.equal(resolveApproveKeyAction({ key: 'Escape' }), 'deny');
  assert.equal(resolveApproveKeyAction({ key: 'Escape', inEditable: true }), null);
  assert.equal(resolveApproveKeyAction({ key: 'Escape', targetTag: 'TEXTAREA' }), null);
  assert.equal(resolveApproveKeyAction({ key: 'Enter', ctrlKey: true, inEditable: true }), 'allow');
});

test('createApproveSubmitGuard blocks duplicate submits and suppresses hideApproveWindow while in flight', () => {
  const guard = createApproveSubmitGuard();
  assert.equal(guard.isSubmitting(), false);
  assert.equal(guard.shouldHideWhenEmpty(), true);

  assert.equal(guard.tryBegin(), true);
  assert.equal(guard.isSubmitting(), true);
  assert.equal(guard.tryBegin(), false);
  assert.equal(guard.shouldHideWhenEmpty(), false);

  guard.end();
  assert.equal(guard.isSubmitting(), false);
  assert.equal(guard.shouldHideWhenEmpty(), true);
});

test('approve window integrates Glisse appearance, scroll resets, and beforeunload cleanup', () => {
  const html = readFileSync(new URL('../../approve.html', import.meta.url), 'utf8');
  const ts = readFileSync(new URL('./main.ts', import.meta.url), 'utf8');
  const css = readFileSync(new URL('./approve.css', import.meta.url), 'utf8');

  assert.match(html, /glisse\.css/);
  assert.match(html, /id="btn-similar"/);
  assert.match(html, /id="btn-trust"/);
  assert.doesNotMatch(html, /id="more-options"/);
  assert.match(html, /操作审批确认[\s\S]*拒绝此项[\s\S]*AI 操作说明[\s\S]*>拒绝<[\s\S]*仅本次允许/);
  assert.match(css, /#455[\s\S]*\.pb\.is-busy/);

  assert.match(ts, /applyAppearanceToDocument/);
  assert.match(ts, /initGlisseGlass/);
  assert.match(ts, /scrollTop\s*=\s*0/);
  assert.match(ts, /beforeunload/);
  assert.match(ts, /allowSimilarPrefix|grantMode/);
  assert.doesNotMatch(ts, /\.innerHTML\s*=/);

  assert.match(css, /\.rc\s*\{[^}]*text-overflow:\s*ellipsis/);
  assert.match(css, /overscroll-behavior:\s*contain/);
  assert.match(css, /@media\s*\(max-width:\s*340px\)/);
  assert.match(css, /\.bd\s*\{[^}]*min-height:\s*88px/);
  // Apple Liquid Glass dialog aesthetics: 16px shell, frosted cards without crude left border, two-group pill footer
  assert.match(css, /\.sh\s*\{[^}]*border-radius:\s*16px/);
  assert.doesNotMatch(css, /border-left:\s*3px\s+solid/);
  assert.match(css, /\.sec-k::before\s*\{/);
  assert.match(css, /\.pb\s*\{[^}]*min-height:\s*34px/);
  assert.match(html, /class="ac-auto"[\s\S]*class="ac-main"/);
  assert.match(css, /\.ac-auto:not\(:has\(button:not\(\[hidden\]\)\)\)\s*\{\s*display:\s*none\s*\}/);
  assert.doesNotMatch(css, /background:\s*var\(--(?:gl|gh)\)\s*,/);
  assert.match(html, /id="btn-full-auto"[^>]*><svg\b/);
  assert.match(ts, /审批提交失败/);
});

test('resolveApproveSubmission sets remember=false for allow_similar and remember=true only for trust_workspace', () => {
  const cmdReq = makeReq({
    id: 'cmd-1',
    kind: { Command: 'Yellow' },
    risk_level: 'Yellow',
    allow_session_grant: true,
    allow_similar_prefix: 'cargo check',
    editable_command: 'cargo check',
  });
  const similarSub = resolveApproveSubmission(cmdReq, true, 'allow_similar', 'cargo check');
  assert.equal(similarSub.approved, true);
  assert.equal(similarSub.remember, false);
  assert.equal(similarSub.trustWs, false);
  assert.equal(similarSub.similarPrefix, 'cargo check');
  assert.equal(similarSub.grantMode, 'allow_similar');
  assert.equal(similarSub.editedCommand, null);

  // Even if caller forces trust_workspace on a command, it must never trust whole workspace
  const forcedTrustOnCmd = resolveApproveSubmission(cmdReq, true, 'trust_workspace', 'cargo check');
  assert.equal(forcedTrustOnCmd.remember, false);
  assert.equal(forcedTrustOnCmd.trustWs, false);
  assert.equal(forcedTrustOnCmd.grantMode, 'allow_once');

  // Editing command disables allow_similar and keeps remember=false
  const editedSub = resolveApproveSubmission(cmdReq, true, 'allow_similar', 'cargo check --all-targets');
  assert.equal(editedSub.remember, false);
  assert.equal(editedSub.similarPrefix, null);
  assert.equal(editedSub.grantMode, 'allow_edited');
  assert.equal(editedSub.editedCommand, 'cargo check --all-targets');

  // Normal file write with trust_workspace sets remember=true and trustWs=true
  const fileReq = makeReq({ id: 'file-1', kind: 'FileWrite', risk_level: 'Yellow', allow_session_grant: true });
  const trustSub = resolveApproveSubmission(fileReq, true, 'trust_workspace');
  assert.equal(trustSub.approved, true);
  assert.equal(trustSub.remember, true);
  assert.equal(trustSub.trustWs, true);
  assert.equal(trustSub.similarPrefix, null);
  assert.equal(trustSub.grantMode, 'trust_workspace');

  // Deny sets remember=false
  const denySub = resolveApproveSubmission(cmdReq, false, 'allow_similar', 'cargo check');
  assert.equal(denySub.approved, false);
  assert.equal(denySub.remember, false);
  assert.equal(denySub.grantMode, 'deny');
});

test('showFullAuto exposes #btn-full-auto for Yellow commands/interpreters/workspace scripts and blocks absolute redlines', () => {
  const html = readFileSync(new URL('../../approve.html', import.meta.url), 'utf8');
  assert.match(html, /id="btn-full-auto"[^>]*class="[^"]*\bb1\b/);
  assert.match(html, /开启全自动模式/);

  // Yellow interpreter command (even with allow_session_grant=false) shows full-auto button
  const pyReq = makeReq({
    id: 'py-1',
    kind: { Command: 'Yellow' },
    risk_level: 'Yellow',
    allow_session_grant: false,
    allow_similar_prefix: null,
    editable_command: 'python a.py',
  });
  const pyBtns = resolveApprovalActionButtons(pyReq, null);
  assert.equal(pyBtns.showFullAuto, true);
  assert.equal(pyBtns.mode, 'none');

  const pySub = resolveApproveSubmission(pyReq, true, 'full_auto', 'python a.py');
  assert.equal(pySub.approved, true);
  assert.equal(pySub.grantMode, 'full_auto');
  assert.equal(pySub.editedCommand, null);

  // Edited command hides full-auto and submits allow_edited
  const editedBtns = resolveApprovalActionButtons(pyReq, 'python b.py');
  assert.equal(editedBtns.showFullAuto, false);
  const editedSub = resolveApproveSubmission(pyReq, true, 'full_auto', 'python b.py');
  assert.equal(editedSub.grantMode, 'allow_edited');

  // Workspace ScriptWrite (Yellow) allows full-auto
  const scriptReq = makeReq({
    id: 'sh-1',
    kind: 'ScriptWrite',
    risk_level: 'Yellow',
    allow_session_grant: true,
  });
  assert.equal(isAbsoluteRedlineApproval(scriptReq), false);
  assert.equal(resolveApprovalActionButtons(scriptReq, null).showFullAuto, true);

  // Absolute redlines MUST hide full-auto and reject full_auto grantChoice
  for (const redReq of [
    makeReq({ kind: { Command: 'Red' }, risk_level: 'Red', allow_session_grant: false }),
    makeReq({ kind: 'OAuthPairing', risk_level: 'Yellow', allow_session_grant: false }),
    makeReq({ kind: { PhoneSensitive: 'sms' }, risk_level: 'Yellow', allow_session_grant: false }),
    makeReq({ kind: 'WindowScreenshot', risk_level: 'Yellow', allow_session_grant: false }),
    makeReq({ kind: 'ScriptWrite', risk_level: 'Red', allow_session_grant: false }),
    makeReq({
      kind: 'Delete',
      risk_level: 'Yellow',
      verified_facts: {
        action_label: '删除',
        files_preview: ['.axon/rules.md'],
        total_files: 1,
        risk_level: 'Red',
        risk_reason: '规则文件',
      },
    }),
  ]) {
    assert.equal(isAbsoluteRedlineApproval(redReq), true);
    assert.equal(resolveApprovalActionButtons(redReq, null).showFullAuto, false);
    const sub = resolveApproveSubmission(redReq, true, 'full_auto');
    assert.notEqual(sub.grantMode, 'full_auto');
  }
});

test('RequireSingleApproval dev-config payloads expose strictly 2 buttons and block trust/similar/full_auto', () => {
  for (const cfgPath of ['.vscode/settings.json', '.mcp.json', '.claude/settings.json', '.husky/pre-commit']) {
    const req = makeReq({
      kind: 'ScriptWrite',
      risk_level: 'Red',
      allow_session_grant: false,
      allow_similar_prefix: null,
      detail: cfgPath,
      verified_facts: {
        action_label: '修改受保护的开发或 AI 配置文件',
        files_preview: [cfgPath],
        total_files: 1,
        risk_level: 'Red',
        risk_reason: '必须由你单次亲自确认',
      },
    });
    assert.equal(isAbsoluteRedlineApproval(req), true);
    const btns = resolveApprovalActionButtons(req, null);
    assert.equal(btns.mode, 'none');
    assert.equal(btns.showTrustWorkspace, false);
    assert.equal(btns.showSimilarCommand, false);
    assert.equal(btns.showFullAuto, false);
    const sub = resolveApproveSubmission(req, true, 'trust_workspace');
    assert.equal(sub.remember, false);
    assert.equal(sub.trustWs, false);
    assert.equal(sub.grantMode, 'allow_once');
  }
});

test('Unicode 16.0.0 Cc/Cf/Zl/Zp guard, 4096B boundary, edit preservation, and safe preview markers', () => {
  assert.equal(UNICODE_TABLE_VERSION, '16.0.0');
  assert.equal(MAX_COMMAND_UTF8_BYTES, 4096);

  // Cc / Cf / Zl / Zp detection
  assert.equal(classifyForbiddenUnicode(0x0000), 'Cc');
  assert.equal(classifyForbiddenUnicode(0x0009), 'Cc');
  assert.equal(classifyForbiddenUnicode(0x001f), 'Cc');
  assert.equal(classifyForbiddenUnicode(0x007f), 'Cc');
  assert.equal(classifyForbiddenUnicode(0x009f), 'Cc');
  assert.equal(classifyForbiddenUnicode(0x00ad), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x061c), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x0890), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x200b), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x202e), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x2069), 'Cf');
  assert.equal(classifyForbiddenUnicode(0xfeff), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x13430), 'Cf');
  assert.equal(classifyForbiddenUnicode(0xe0001), 'Cf');
  assert.equal(classifyForbiddenUnicode(0x2028), 'Zl');
  assert.equal(classifyForbiddenUnicode(0x2029), 'Zp');
  assert.equal(classifyForbiddenUnicode(0x4e2d), null); // '中'
  assert.equal(classifyForbiddenUnicode(0x0020), null); // space

  // 4095 / 4096 / 4097 B UTF-8 boundaries (ASCII & multi-byte Chinese)
  assert.equal(validateCommandInput('a'.repeat(4095)).ok, true);
  assert.equal(validateCommandInput('a'.repeat(4096)).ok, true);
  const overAscii = validateCommandInput('a'.repeat(4097));
  assert.equal(overAscii.ok, false);
  if (!overAscii.ok) assert.match(overAscii.reason, /4096/);

  const cn4096 = '字'.repeat(1365) + 'a'; // 1365*3 + 1 = 4096
  assert.equal(validateCommandInput(cn4096).ok, true);
  const cn4097 = '字'.repeat(1365) + 'ab'; // 4097
  assert.equal(validateCommandInput(cn4097).ok, false);

  // resolveCommandEdit MUST NOT strip trailing \u2028 or \t into null (unedited)
  assert.equal(resolveCommandEdit('echo ok', 'echo ok'), null);
  assert.equal(resolveCommandEdit('echo ok', 'echo ok\u2028'), 'echo ok\u2028');
  assert.equal(resolveCommandEdit('echo ok', 'echo ok\t'), 'echo ok\t');
  const overEdit = 'x'.repeat(4097);
  assert.equal(resolveCommandEdit('echo ok', overEdit), overEdit);

  // resolveApproveSubmission forwards invalid edited command so backend rejects without fallback
  const cmdReq = makeReq({
    kind: { Command: 'Yellow' },
    editable_command: 'echo ok',
    allow_session_grant: true,
    allow_similar_prefix: 'echo ok',
  });
  const badSub = resolveApproveSubmission(cmdReq, true, 'full_auto', 'echo ok\u202E');
  assert.equal(badSub.editedCommand, 'echo ok\u202E');
  assert.equal(badSub.grantMode, 'allow_edited');

  // Preview exempts normal \t/\r/\n in code diffs while visibly marking Cf/Zl/Zp/other Cc
  assert.equal(findForbiddenUnicode('fn main() {\r\n\tlet a = "中文";\r\n}', true), null);
  const safePreview = renderSafePreviewSegments('\tlet s = "中文";', true);
  assert.equal(safePreview.hasMarkers, false);

  const dangerousPreview = renderSafePreviewSegments('let x = "a\u202Eb";', true);
  assert.equal(dangerousPreview.hasMarkers, true);
  assert.ok(dangerousPreview.segments.some((s) => s.kind === 'marker' && s.value === '[U+202E RLO]'));

  // Zero hardcoded colors & zero innerHTML in src/approve/main.ts
  const ts = readFileSync(new URL('./main.ts', import.meta.url), 'utf8');
  assert.doesNotMatch(ts, /\.innerHTML\s*=/);
  assert.doesNotMatch(ts, /#[0-9a-fA-F]{3,8}\b/);
  assert.doesNotMatch(ts, /\brgba?\s*\(/i);
});

class MiniEl {
  tagName: string;
  className = '';
  textContent = '';
  id = '';
  title = '';
  type = '';
  hidden = false;
  dataset: Record<string, string> = {};
  attrs: Record<string, string> = {};
  children: MiniEl[] = [];
  listeners = new Map<string, Array<() => void>>();
  classList = {
    toggle: (cls: string, force?: boolean) => {
      const set = new Set(this.className.split(/\s+/).filter(Boolean));
      const has = set.has(cls);
      const next = force ?? !has;
      if (next) set.add(cls);
      else set.delete(cls);
      this.className = [...set].join(' ');
      return next;
    },
    contains: (cls: string) => this.className.split(/\s+/).includes(cls),
  };

  constructor(tag: string) {
    this.tagName = tag.toUpperCase();
  }

  setAttribute(k: string, v: string): void {
    this.attrs[k] = v;
  }

  getAttribute(k: string): string | null {
    return this.attrs[k] ?? null;
  }

  addEventListener(ev: string, fn: () => void): void {
    const arr = this.listeners.get(ev) ?? [];
    arr.push(fn);
    this.listeners.set(ev, arr);
  }

  click(): void {
    for (const fn of this.listeners.get('click') ?? []) fn();
  }

  append(...nodes: MiniEl[]): void {
    this.children.push(...nodes);
  }

  appendChild(node: MiniEl): MiniEl {
    this.children.push(node);
    return node;
  }

  replaceChildren(...nodes: MiniEl[]): void {
    this.children = [...nodes];
  }

  findAll(pred: (el: MiniEl) => boolean): MiniEl[] {
    const out: MiniEl[] = [];
    if (pred(this)) out.push(this);
    for (const c of this.children) out.push(...c.findAll(pred));
    return out;
  }
}

test('diff_view parses multi-file git diffs, quoted UTF-8 paths, headerless hunks, and 4 UI states while keeping Unicode marker guards', () => {
  assert.equal(unquoteGitPath('"src/\\344\\270\\255\\346\\226\\207.ts"'), 'src/中文.ts');

  const multiPatch = [
    'diff --git a/src/a.ts b/src/a.ts',
    'index 1111111..2222222 100644',
    '--- a/src/a.ts',
    '+++ b/src/a.ts',
    '@@ -1,3 +1,3 @@',
    ' const a = 1;',
    '-const b = 2;',
    '+const b = 3;',
    ' export { a, b };',
    'diff --git a/src/new.ts b/src/new.ts',
    'new file mode 100644',
    '--- /dev/null',
    '+++ b/src/new.ts',
    '@@ -0,0 +1,2 @@',
    '+export const ok = true;',
    '+const x = "a\u202Eb";',
  ].join('\n');

  const parsedMulti = parseDiffPatch(multiPatch);
  assert.equal(parsedMulti.state, 'normal');
  assert.equal(parsedMulti.files.length, 2);
  assert.equal(parsedMulti.totalAdditions, 3);
  assert.equal(parsedMulti.totalDeletions, 1);
  assert.equal(parsedMulti.files[0].status, 'M');
  assert.equal(parsedMulti.files[0].lines[1].oldNum, 1);
  assert.equal(parsedMulti.files[0].lines[1].newNum, 1);
  assert.equal(parsedMulti.files[0].lines[2].oldNum, 2);
  assert.equal(parsedMulti.files[0].lines[2].newNum, undefined);
  assert.equal(parsedMulti.files[0].lines[3].newNum, 2);
  assert.equal(parsedMulti.files[1].status, 'A');
  assert.equal(parsedMulti.files[1].path, 'src/new.ts');

  // Headerless hunk snippet still renders line numbers and counts
  const parsedHunk = parseDiffPatch('@@ -10,2 +10,2 @@\n-old\n+new\n ctx', 'src/single.ts');
  assert.equal(parsedHunk.state, 'normal');
  assert.equal(parsedHunk.files.length, 1);
  assert.equal(parsedHunk.files[0].path, 'src/single.ts');
  assert.equal(parsedHunk.files[0].additions, 1);
  assert.equal(parsedHunk.files[0].deletions, 1);

  // Deleted markdown rule starting with `--- ` inside a hunk stays a delete line
  const mdPatch = [
    'diff --git a/README.md b/README.md',
    '--- a/README.md',
    '+++ b/README.md',
    '@@ -1,1 +1,1 @@',
    '--- rule',
    '+new line',
  ].join('\n');
  const parsedMd = parseDiffPatch(mdPatch);
  assert.equal(parsedMd.files.length, 1);
  assert.equal(parsedMd.files[0].deletions, 1);
  assert.equal(parsedMd.files[0].additions, 1);

  // Empty & malformed error fallback
  assert.equal(parseDiffPatch('   ').state, 'empty');
  assert.equal(parseDiffPatch('not a diff payload at all').state, 'error');

  // DOM rendering check for 4 states + Unicode RLO detection + collapse/expand
  const globals = globalThis as { document?: unknown };
  const prevDoc = globals.document;
  try {
    globals.document = {
      createElement: (tag: string) => new MiniEl(tag),
      createTextNode: (v: string) => {
        const node = new MiniEl('#text');
        node.textContent = v;
        return node;
      },
    };

    const loadingView = createDiffView('', { state: 'loading' });
    assert.equal(loadingView.state, 'loading');
    assert.equal(loadingView.element.dataset.diffState, 'loading');
    assert.equal(loadingView.element.getAttribute('aria-busy'), 'true');

    const emptyView = createDiffView('');
    assert.equal(emptyView.state, 'empty');
    assert.equal(emptyView.element.dataset.diffState, 'empty');

    let errSawMarker = false;
    const errView = createDiffView('broken\u202Etext', {
      renderSafeText: (target, value) => {
        const segs = renderSafePreviewSegments(value, true);
        target.textContent = segs.segments.map((s) => s.value).join('');
        return segs.hasMarkers;
      },
      onMarkersDetected: (hit) => { errSawMarker = hit; },
    });
    assert.equal(errView.state, 'error');
    assert.equal(errSawMarker, true);
    assert.equal(errView.hasMarkers, true);

    let multiSawMarker = false;
    const normalView = createDiffView(multiPatch, {
      defaultExpanded: false,
      renderSafeText: (target, value) => {
        const segs = renderSafePreviewSegments(value, true);
        target.textContent = segs.segments.map((s) => s.value).join('');
        return segs.hasMarkers;
      },
      onMarkersDetected: (hit) => { multiSawMarker = hit; },
    });
    assert.equal(normalView.state, 'normal');
    assert.equal(multiSawMarker, true);
    const rootEl = normalView.element as unknown as MiniEl;
    const bodies = rootEl.findAll((el) => el.className === 'diff-file-body');
    assert.equal(bodies.length, 2);
    // File 0 has no markers -> respects defaultExpanded=false; file 1 has RLO -> MUST stay expanded!
    assert.equal(bodies[0].hidden, true);
    assert.equal(bodies[1].hidden, false);

    // Clicking file 0 toggle expands it; collapse-all closes both
    const toggles = rootEl.findAll((el) => el.dataset.diffAction === 'toggle-file');
    toggles[0].click();
    assert.equal(bodies[0].hidden, false);
    const collapseBtn = rootEl.findAll((el) => el.dataset.diffAction === 'collapse-all')[0];
    collapseBtn.click();
    assert.equal(bodies[0].hidden, true);
    assert.equal(bodies[1].hidden, true);
  } finally {
    if (prevDoc === undefined) delete globals.document;
    else globals.document = prevDoc;
  }

  // Static token & hygiene assertions for diff_view.ts / diff_view.css / approve.css
  const dvTs = readFileSync(new URL('../shared/diff_view.ts', import.meta.url), 'utf8');
  const dvCss = readFileSync(new URL('../shared/diff_view.css', import.meta.url), 'utf8');
  const apCss = readFileSync(new URL('./approve.css', import.meta.url), 'utf8');
  assert.match(dvTs, /Adapted from rein1t\/agy-agent-team \(MIT\)/);
  assert.doesNotMatch(dvTs, /\.innerHTML\s*=/);
  assert.doesNotMatch(dvTs, /\bany\b|@ts-ignore/);
  assert.doesNotMatch(dvCss, /#[0-9a-fA-F]{3,8}\b|\brgba?\s*\(/i);
  assert.doesNotMatch(dvCss, /backdrop-filter:\s*blur/i);
  assert.match(apCss, /@import '\.\.\/shared\/diff_view\.css';/);
  for (const m of dvCss.matchAll(/font-size:\s*(\d+(?:\.\d+)?)px/g)) {
    assert.ok(Number(m[1]) >= 12, `diff_view.css font-size ${m[1]}px must be >= 12px`);
  }
});

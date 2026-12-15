import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  createApproveSubmitGuard,
  isAbsoluteRedlineApproval,
  resolveApprovalActionButtons,
  resolveApproveKeyAction,
  resolveApproveSubmission,
} from './main.ts';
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
  assert.match(html, /不同意此项/);

  assert.match(ts, /applyAppearanceToDocument/);
  assert.match(ts, /initGlisseGlass/);
  assert.match(ts, /scrollTop\s*=\s*0/);
  assert.match(ts, /beforeunload/);
  assert.match(ts, /allowSimilarPrefix|grantMode/);
  assert.doesNotMatch(ts, /\.innerHTML\s*=/);

  assert.match(css, /\.rc\s*\{[^}]*text-overflow:\s*ellipsis/);
  assert.match(css, /overscroll-behavior:\s*contain/);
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
  assert.match(html, /以后全自动（别再问我）/);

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
        files_preview: ['.lingo/rules.md'],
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

import { parseUnifiedDiffLines } from '../shared/diff.ts';
import { byId, evOn, formatActivityTime } from '../shared/format.ts';
import { askConfirm, formatIpcError, ipc, isTauriRuntime } from '../shared/ipc.ts';
import { attachHoldToConfirm } from '../shared/ui_moments.ts';
import { escapeXml } from './charts.ts';
import { dashPrefs, hooks, resolveWorkspaceDisplay, showToast, state, STATUS_TEXT } from './ctx.ts';

let sessionHoldDisposers: Array<() => void> = [];

export function disposeSessionHoldButtons(): void {
  for (const dispose of sessionHoldDisposers) {
    try { dispose(); } catch {}
  }
  sessionHoldDisposers = [];
}

export function renderSessions(): void {
  const listEl = byId('sessionsList');
  const detailEl = byId('sessionDetailPane');
  if (!listEl || !detailEl) return;
  disposeSessionHoldButtons();

  if (!state.se.length) {
    listEl.innerHTML = '<div class="dash-sub-meta">暂无远端会话操作记录。远端 AI 接入智枢后将按任务分组审计。</div>';
    detailEl.innerHTML = '<div class="dash-sub-meta">选择左侧会话以查看每步操作详情、代码变更对比与检查点撤回。</div>';
    return;
  }

  if (!state.ss || !state.se.some((s) => s.session_id === state.ss)) {
    state.ss = state.se[0].session_id;
    dashPrefs.sl = 60;
  }

  listEl.innerHTML = state.se
    .map((s) => {
      const active = s.session_id === state.ss ? ' active' : '';
      const timeRange = `${formatActivityTime(s.started_at_ms, true)} - ${formatActivityTime(s.ended_at_ms, true)}`;
      const wsDisplay = resolveWorkspaceDisplay(s.workspace_id);
      return (
        `<button class="dash-session-item${active}" type="button" data-session-id="${escapeXml(s.session_id)}">`
        + `<div class="dash-session-top"><span class="ellipsis-cell" title="${escapeXml(wsDisplay.fullPath)}">${escapeXml(wsDisplay.name)}</span><span>${s.total_steps} 步</span></div>`
        + `<div class="dash-session-meta"><span>${escapeXml(timeRange)}</span><span>变更 ${s.mutating_steps} · 可撤回 ${s.checkpoint_ids.length}</span></div>`
        + `</button>`
      );
    })
    .join('');

  const selected = state.se.find((s) => s.session_id === state.ss) ?? state.se[0];
  const selectedWs = resolveWorkspaceDisplay(selected.workspace_id);
  const filesChips = selected.files_touched.length
    ? selected.files_touched
        .map((f) => `<span class="runtime-chip ellipsis-cell" style="max-width:220px" title="${escapeXml(f)}">${escapeXml(f)}</span>`)
        .join('')
    : '<span class="dash-sub-meta">无文件写入变更</span>';

  const totalEvents = selected.events.length;
  const visibleEvents = selected.events.slice(0, dashPrefs.sl);
  const stepsHtml = visibleEvents
    .map((ev) => {
      const diffHtml = ev.diff_preview
        ? `<div class="diff-box">${parseUnifiedDiffLines(ev.diff_preview)
            .map((line) => `<div class="diff-line diff-${line.kind}">${escapeXml(line.text)}</div>`)
            .join('')}</div>`
        : '';
      const undoBtn = ev.checkpoint_id
        ? `<button class="dash-mini-btn" type="button" data-undo-cp="${escapeXml(ev.checkpoint_id)}" title="长按以确认撤回此步">长按撤回</button>`
        : '';
      return (
        `<div class="dash-step-card">`
        + `<div class="dash-step-head">`
        + `<div><strong>${escapeXml(ev.tool)}</strong> <span class="dash-sub-meta">${escapeXml(STATUS_TEXT[ev.status] ?? ev.status)} · ${escapeXml(formatActivityTime(ev.ts_unix_ms))}</span></div>`
        + undoBtn
        + `</div>`
        + `<div class="dash-sub-meta" title="${escapeXml(ev.summary)}">${escapeXml(ev.summary)}</div>`
        + diffHtml
        + `</div>`
      );
    })
    .join('');

  const rollbackAllBtn = selected.checkpoint_ids.length
    ? `<button id="rollbackSessionBtn" class="dash-btn-danger" type="button" title="长按 0.7 秒确认整段撤回">长按整段撤回 (${selected.checkpoint_ids.length} 个检查点)</button>`
    : '<span class="dash-sub-meta">无可撤回检查点</span>';

  const loadMoreBtn =
    totalEvents > dashPrefs.sl
      ? `<button id="loadMoreStepsBtn" class="dash-mini-btn" type="button" style="align-self:center;margin:6px 0">加载更多步骤（已显示 ${visibleEvents.length} / ${totalEvents} 步）</button>`
      : '';

  detailEl.innerHTML =
    `<div class="dash-section-head">`
    + `<div><div class="dash-section-title" title="${escapeXml(selected.session_id)}">远端会话 ${escapeXml(selected.session_id)}</div><div class="dash-sub-meta" title="${escapeXml(selectedWs.fullPath)}">${escapeXml(selectedWs.name)} · ${selected.total_steps} 步 (${selected.failed_steps} 失败)</div></div>`
    + rollbackAllBtn
    + `</div>`
    + `<div class="dash-runtimes-bar">${filesChips}</div>`
    + stepsHtml
    + loadMoreBtn;

  evOn(byId('loadMoreStepsBtn'), 'click', () => {
    dashPrefs.sl += 80;
    renderSessions();
  });
  const rollbackBtn = byId('rollbackSessionBtn');
  if (rollbackBtn instanceof HTMLButtonElement) {
    sessionHoldDisposers.push(
      attachHoldToConfirm(rollbackBtn, {
        durationMs: 700,
        holdLabel: '长按确认整段撤回',
        onConfirm: () => handleRollbackSession(selected.checkpoint_ids, true),
      }),
    );
  }
  for (const btn of detailEl.querySelectorAll('[data-undo-cp]')) {
    if (btn instanceof HTMLButtonElement && btn.dataset.undoCp) {
      const cpId = btn.dataset.undoCp;
      sessionHoldDisposers.push(
        attachHoldToConfirm(btn, {
          durationMs: 700,
          holdLabel: '长按确认撤回此步',
          onConfirm: () => handleUndoCheckpoint(cpId, true),
        }),
      );
    }
  }
}

async function handleRollbackSession(checkpointIds: string[], skipConfirm = false): Promise<void> {
  if (!checkpointIds.length || !isTauriRuntime()) return;
  if (!skipConfirm && !(await askConfirm(`确定要一次撤回这 ${checkpointIds.length} 处改动，把文件恢复到操作前的样子吗？`, '确认撤回'))) return;
  try {
    const res = await ipc.rollbackSession(checkpointIds);
    const errText = res.errors.length ? `（${res.errors.length} 个失败：${formatIpcError(res.errors[0])}）` : '';
    showToast(`整段撤回完成：已恢复 ${res.restored} 处改动${errText}`);
    await hooks.loadSessions();
  } catch (err) {
    showToast(`整段撤回失败：${formatIpcError(err)}`);
  }
}

async function handleUndoCheckpoint(checkpointId: string, skipConfirm = false): Promise<void> {
  if (!isTauriRuntime()) return;
  if (!skipConfirm && !(await askConfirm('确定要把这处改动恢复到操作前的样子吗？当前文件里的新改动会被覆盖。', '确认撤回'))) return;
  try {
    const restored = await ipc.undoCheckpoint(checkpointId);
    showToast(`已撤回此步，恢复 ${restored.length} 个文件`);
    await hooks.loadSessions();
  } catch (err) {
    showToast(`撤回失败：${formatIpcError(err)}`);
  }
}

export function bindSessionsEvents(): void {
  evOn(byId('fpGotoBridgeBtn'), 'click', () => {
    state.tab = 'sessions';
    hooks.renderAll();
    hooks.openSessions();
  });
  evOn(byId('refreshSessionsBtn'), 'click', () => hooks.openSessions());
  evOn(byId('sessionsList'), 'click', (ev) => {
    const item = ev.target instanceof Element ? ev.target.closest('[data-session-id]') : null;
    if (!(item instanceof HTMLElement)) return;
    const nextId = item.dataset.sessionId ?? null;
    if (nextId !== state.ss) dashPrefs.sl = 60;
    state.ss = nextId;
    renderSessions();
  });
}

import {
  askConfirm,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type CheckpointSummary,
} from '../shared/ipc.ts';
import { attachHoldToConfirm } from '../shared/ui_moments.ts';
import {
  ACTIVITY_STATUS_LABELS,
  basenameOfPath,
  byId,
  domBtn,
  domEl as mk,
  evOn,
  formatRelativeTime,
  resolveWorkspaceLabel,
} from '../shared/format.ts';
import {
  countCombinedUndoableCheckpoints,
  formatActivityTime,
  groupActivitiesFallback,
  parseUnifiedDiffLines,
  selectDiskFallbackCheckpoints,
} from './logic.ts';
import {
  appStore,
  buttonById,
  confirmUndo,
  coreCtrl,
  fail,
  failMsg,
  isStale,
  mkBtn,
  routerCtrl,
  setTxt,
  toast,
  TOOL_LABELS,
  uiStore,
  type PanelCtx,
} from './ctx.ts';

export interface HomeSessionsController {
  executeTimedUndo: (mins: 5 | 15, skipConfirm?: boolean) => Promise<void>;
  renderSessionsCard: () => void;
  loadCheckpoints: (showError?: boolean) => Promise<void>;
  refreshSessions: () => Promise<void>;
  dispose: () => void;
}

export function createHomeSessionsController(ctx: PanelCtx): HomeSessionsController {
  const { s } = ctx;
  let expandedSessionId: string | null = null;
  let sessionsStageHoldDisposers: Array<() => void> = [];

  const disposeSessionsStageHolds = () => {
    for (const fn of sessionsStageHoldDisposers) {
      try { fn(); } catch {}
    }
    sessionsStageHoldDisposers = [];
  };

  const executeTimedUndo = async (mins: 5 | 15, skipConfirm = false) => {
    const undo = countCombinedUndoableCheckpoints(appStore.get()?.recent_activities ?? [], s.cps);
    const cnt = mins === 5 ? undo.m5 : undo.m15;
    if (cnt <= 0) return toast(`最近 ${mins} 分钟内没有可恢复的改动`);
    if (
      !skipConfirm &&
      !(await askConfirm(`确定要撤回最近 ${mins} 分钟内的全部 AI 改动吗？当前文件里的新改动会被恢复为修改前版本。`, '确认撤回'))
    ) {
      return;
    }
    try {
      const restored = await ipc.undoCheckpoint(undefined, mins);
      toast(`已撤回 ${restored.length} 项改动`);
      await coreCtrl.refreshAll();
    } catch (err) {
      fail(err);
    }
  };

  const mkSessionRow = (
    titleText: string,
    titleAttr: string,
    subText: string,
    subAttr: string,
    btnEl: HTMLElement | null,
    exp?: boolean,
  ) => {
    const card = mk('div', `session-card${exp ? ' expanded' : ''}`);
    const head = mk('div', 'session-head');
    const main = mk('div', 'session-main');
    const tEl = mk('span', 'session-title', titleText);
    if (titleAttr) tEl.title = titleAttr;
    const sEl = mk('span', 'session-sub', subText);
    if (subAttr) sEl.title = subAttr;
    main.append(tEl, sEl);
    const acts = mk('div', 'session-actions');
    if (btnEl) acts.append(btnEl);
    head.append(main, acts);
    card.append(head);
    return { card, head };
  };

  const renderSessionsCard = () => {
    const appSnap = appStore.get();
    const rawEvents = appSnap?.recent_activities ?? [];
    const groups = s.sess.length > 0 ? s.sess : groupActivitiesFallback(rawEvents, appSnap?.active_workspace_id ?? '');

    const undoneIds = new Set(s.cps.filter((c) => c.undone).map((c) => c.id));
    const undo = countCombinedUndoableCheckpoints(rawEvents, s.cps);
    const coveredCpIds = new Set<string>();
    for (const g of groups) {
      for (const id of g.checkpoint_ids) coveredCpIds.add(id);
      for (const ev of g.events) {
        if (ev.checkpoint_id) coveredCpIds.add(ev.checkpoint_id);
      }
    }
    const diskFallback = selectDiskFallbackCheckpoints(s.cps, coveredCpIds);

    setTxt(
      'sessions-meta',
      groups.length > 0 ? `${groups.length} 组` : diskFallback.length > 0 ? `${diskFallback.length} 条可还原` : '0 组',
    );
    setTxt('btn-undo-5m', undo.m5 ? `撤回 5m (${undo.m5})` : '撤回 5m');
    setTxt('btn-undo-15m', undo.m15 ? `15m (${undo.m15})` : '15m');
    const b5 = buttonById('btn-undo-5m');
    const b15 = buttonById('btn-undo-15m');
    if (b5) b5.dataset.holdBypass = undo.m5 <= 0 ? '1' : '0';
    if (b15) b15.dataset.holdBypass = undo.m15 <= 0 ? '1' : '0';

    const populateSessionsList = (list: HTMLElement | null, maxGroups: number) => {
      if (!list) return;
      list.replaceChildren();
      if (groups.length === 0 && diskFallback.length === 0) {
        list.append(mk('div', 'empty-quiet', '暂无远端会话记录 · 连上 AI 后自动按任务归组'));
        return;
      }

      for (const group of groups.slice(0, maxGroups)) {
        const isExp = expandedSessionId === group.session_id;
        const activeCpIds = group.checkpoint_ids.filter((id) => !undoneIds.has(id));
        const rbBtn = group.checkpoint_ids.length > 0
          ? domBtn('micro-btn', activeCpIds.length > 0 ? `整段撤回 (${activeCpIds.length})` : '已整段撤回', (ev) =>
              void confirmUndo(
                ev,
                `确定要一次撤回这 ${activeCpIds.length} 处改动，把文件恢复到操作前的样子吗？`,
                '确认撤回',
                async () => {
                  const res = await ipc.rollbackSession(activeCpIds);
                  toast(res.errors.length > 0
                    ? `已撤回 ${res.restored} 处，${res.errors.length} 项失败：${formatIpcError(res.errors[0])}`
                    : `已整段撤回 ${res.restored} 处改动`);
                },
                '整段撤回失败',
              ), activeCpIds.length === 0)
          : null;
        const wsLabel = resolveWorkspaceLabel(group.workspace_id, appSnap);
        const timeRange = `${formatActivityTime(group.started_at_ms, true)}–${formatActivityTime(group.ended_at_ms, true)}`;
        const filesSummary = group.files_touched.length > 0 ? ` · ${group.files_touched.slice(0, 2).map(basenameOfPath).join(', ')}` : '';
        const { card, head } = mkSessionRow(
          `${wsLabel} · ${group.total_steps} 步${group.mutating_steps > 0 ? ` (${group.mutating_steps} 处改动)` : ''}`,
          [wsLabel, ...group.files_touched].join('\n'),
          `${timeRange}${filesSummary}${group.failed_steps > 0 ? ` · ${group.failed_steps} 失败` : ''}`,
          group.files_touched.join(', '),
          rbBtn,
          isExp,
        );
        evOn(head, 'click', () => {
          expandedSessionId = expandedSessionId === group.session_id ? null : group.session_id;
          renderSessionsCard();
        });

        const acc = mk('div', 'row-accordion');
        const inner = mk('div', 'row-accordion-inner');
        const content = mk('div', 'acc-content');

        for (const step of group.events) {
          const stepEl = mk('div', 'session-step');
          const stepHead = mk('div', 'session-step-head');
          stepHead.append(
            mk('span', undefined, `${TOOL_LABELS[step.tool] ?? step.tool} · ${ACTIVITY_STATUS_LABELS[step.status] ?? step.status} · ${formatActivityTime(step.ts_unix_ms)}`),
          );
          if (step.checkpoint_id) {
            const cid = step.checkpoint_id;
            const isUndone = undoneIds.has(cid);
            const undoStep = mkBtn('micro-btn', isUndone ? '已还原' : '撤销', isUndone);
            evOn(undoStep, 'click', (ev) =>
              void confirmUndo(
                ev,
                '确定要把这步改动恢复到修改前的样子吗？当前文件里的新改动会被覆盖。',
                '确认撤回',
                async () => {
                  const restored = await ipc.undoCheckpoint(cid);
                  toast(`已撤销 ${restored.length} 个文件改动`);
                },
                '撤销失败',
              ),
            );
            stepHead.append(undoStep);
          }
          const sumEl = mk('div', 'small', step.summary);
          sumEl.title = step.summary;
          stepEl.append(stepHead, sumEl);

          if (step.diff_preview) {
            const diffBox = mk('div', 'diff-box');
            for (const dl of parseUnifiedDiffLines(step.diff_preview).slice(0, 12)) {
              diffBox.append(mk('div', `diff-line diff-${dl.kind}`, dl.text));
            }
            stepEl.append(diffBox);
          }
          content.append(stepEl);
        }

        inner.append(content);
        acc.append(inner);
        card.append(head, acc);
        list.append(card);
      }

      if (diskFallback.length > 0) {
        if (groups.length > 0) list.append(mk('div', 'sessions-section-sep', '本机文件改前备份（可随时还原）'));
        for (const cp of diskFallback.slice(0, Math.max(5, maxGroups))) {
          const opLabel = cp.op === 'delete' ? '删掉的' : cp.op === 'move' ? '移动的' : '改过的';
          const { card } = mkSessionRow(
            `${opLabel} ${cp.target_name}`,
            cp.target_path,
            `${formatRelativeTime(cp.ts_unix_secs * 1000)}${cp.undone ? ' · 已还原' : ' · 来自本机备份'}`,
            '',
            domBtn('micro-btn', cp.undone ? '已还原' : '还原', (ev) =>
              void confirmUndo(ev, `确定要把「${cp.target_name}」恢复到 AI 改之前的样子吗？当前文件里的新改动会被覆盖。`, '确认还原', async () => {
                await ipc.undoCheckpoint(cp.id);
                toast(`已还原「${cp.target_name}」`);
              }, '还原失败'), cp.undone),
          );
          list.append(card);
        }
      }
    };

    populateSessionsList(byId('sessions-list'), 6);

    const sessionsStage = byId('panel-sessions-view');
    if (sessionsStage) {
      disposeSessionsStageHolds();
    }
    if (sessionsStage && uiStore.getView() === 'sessions') {
      sessionsStage.replaceChildren();
      const tb = mk('div', 'subview-toolbar');
      const summaryText = groups.length > 0
        ? `远端会话与评估 · ${groups.length} 组`
        : diskFallback.length > 0
          ? `本机备份还原 · ${diskFallback.length} 条`
          : '远端会话与评估 · 0 组';
      const acts = mk('div', 'card-toolbar-actions');
      for (const mins of [5, 15] as const) {
        const count = mins === 5 ? undo.m5 : undo.m15;
        const b = mkBtn('micro-btn', count ? `撤回 ${mins}m (${count})` : `撤回 ${mins}m`);
        b.dataset.holdBypass = count <= 0 ? '1' : '0';
        sessionsStageHoldDisposers.push(
          attachHoldToConfirm(b, {
            durationMs: 700,
            holdLabel: '长按以撤回',
            onConfirm: () => executeTimedUndo(mins, true),
          }),
        );
        acts.append(b);
      }
      tb.append(mk('span', 'micro-label', summaryText), acts);
      const fullList = mk('div', 'sessions-list');
      populateSessionsList(fullList, 24);
      sessionsStage.append(tb, fullList);
    }
  };

  const renderCheckpoints = (items: CheckpointSummary[]) => {
    const box = byId('checkpoint-undo-list');
    if (!box) return;
    box.replaceChildren();
    if (!items.length) {
      box.append(mk('div', 'muted small', '暂无 AI 修改可还原记录'));
      return;
    }
    for (const cp of items) {
      const row = mk('div', 'checkpoint-undo-row');
      const left = mk('div', 'min-w-0');
      const title = mk('div', 'small bold', `${cp.op === 'delete' ? '删除' : '修改'} ${cp.target_name}`);
      const sub = mk('div', 'muted small', `${formatRelativeTime(cp.ts_unix_secs * 1000)}${cp.undone ? ' · 已还原' : ''}`);
      sub.title = cp.target_path;
      left.append(title, sub);
      const btn = mkBtn('micro-btn', cp.undone ? '已还原' : '还原', cp.undone);
      evOn(btn, 'click', (ev) =>
        void confirmUndo(
          ev,
          `确定要将「${cp.target_name}」恢复到此前的备份版本吗？`,
          '确认还原',
          async () => {
            await ipc.undoCheckpoint(cp.id);
            toast(`已还原「${cp.target_name}」`);
          },
          '还原失败',
        ),
      );
      row.append(left, btn);
      box.append(row);
    }
  };

  const loadCheckpoints = async (showError = false) => {
    if (!isTauriRuntime()) return;
    try {
      s.cps = await ipc.listRecentCheckpoints(20);
      renderCheckpoints(s.cps);
      renderSessionsCard();
    } catch (err) {
      const box = byId('checkpoint-undo-list');
      if (box) box.replaceChildren(mk('div', 'muted small', `加载还原点失败：${formatIpcError(err)}`));
      if (showError) failMsg('加载还原点列表失败')(err);
    }
  };

  const refreshSessions = async () => {
    if (!isTauriRuntime()) return;
    const reqSeq = ++s.sSeq;
    const reqWsId = appStore.get()?.active_workspace_id ?? '';
    try {
      const [sessRes, cpRes] = await Promise.allSettled([ipc.getActivitySessions(20), ipc.listRecentCheckpoints(20)]);
      if (reqSeq !== s.sSeq || isStale(reqWsId)) return;
      if (sessRes.status === 'fulfilled') s.sess = sessRes.value;
      if (cpRes.status === 'fulfilled') {
        s.cps = cpRes.value;
        renderCheckpoints(s.cps);
      }
      renderSessionsCard();
      routerCtrl.renderToolboxes();
    } catch {
      if (reqSeq === s.sSeq) {
        renderSessionsCard();
        routerCtrl.renderToolboxes();
      }
    }
  };

  return {
    executeTimedUndo,
    renderSessionsCard,
    loadCheckpoints,
    refreshSessions,
    dispose: disposeSessionsStageHolds,
  };
}

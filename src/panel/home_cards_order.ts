import { DEFAULT_HOME_MODULE_PREFS, ipc, isTauriRuntime, type HomeModulePref } from '../shared/ipc.ts';
import {
  byId,
  createVerticalDragSnapshot,
  domEl as mk,
  edgeScrollDelta,
  evOn,
  HOME_MODULE_META,
  normalizeHomeModules,
  reorderHomeModules,
  resolveVerticalDrag,
} from '../shared/format.ts';
import { coreCtrl, mkBtn, onClick, setTxt, toast, type PanelCtx } from './ctx.ts';

export interface HomeCardsOrderController {
  isHeatmapHidden: () => boolean;
  applyHomeModulesLayout: (prefs: ReadonlyArray<HomeModulePref>) => void;
  renderModulePrefsList: () => void;
}

export function createHomeCardsOrder(
  ctx: PanelCtx,
  onHeatmapRevealed: () => void,
): HomeCardsOrderController {
  const { modulesFlow, s } = ctx;
  let dragActive = false;

  const isHeatmapHidden = (): boolean => {
    if (s.mods.some((m) => m.id === 'heatmap' && !m.visible)) return true;
    const card = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="heatmap"]');
    return Boolean(card?.hidden);
  };

  const applyHomeModulesLayout = (prefs: ReadonlyArray<HomeModulePref>) => {
    s.mods = normalizeHomeModules(prefs);
    const visibleCount = s.mods.filter((m) => m.visible).length;
    setTxt('summary-modules', `${visibleCount}/${s.mods.length} 显示`);
    for (const pref of s.mods) {
      const card = modulesFlow.querySelector<HTMLElement>(`.home-card[data-module-id="${pref.id}"]`);
      if (!card) continue;
      card.hidden = !pref.visible;
      modulesFlow.append(card);
    }
    const webquotaCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="webquota"]');
    if (webquotaCard) {
      webquotaCard.hidden = false;
      const limitsCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="limits"]');
      if (limitsCard && limitsCard.nextSibling) modulesFlow.insertBefore(webquotaCard, limitsCard.nextSibling);
      else if (limitsCard) modulesFlow.append(webquotaCard);
      else modulesFlow.prepend(webquotaCard);
    }
    const toolboxCard = modulesFlow.querySelector<HTMLElement>('.home-card[data-module-id="toolbox"]');
    if (toolboxCard) {
      toolboxCard.hidden = false;
      if (webquotaCard && webquotaCard.nextSibling) modulesFlow.insertBefore(toolboxCard, webquotaCard.nextSibling);
      else if (webquotaCard) modulesFlow.append(toolboxCard);
      else modulesFlow.prepend(toolboxCard);
    }
    if (!isHeatmapHidden()) onHeatmapRevealed();
  };

  const persistModulePrefs = (next: HomeModulePref[]) => {
    applyHomeModulesLayout(next);
    renderModulePrefsList();
    if (!isTauriRuntime()) return;
    coreCtrl.runSnap(ipc.updateMonitorConfig({ home_modules: next }), undefined, '保存模块布局失败');
  };

  const renderModulePrefsList = () => {
    const list = byId('module-pref-list');
    if (!list || dragActive) return;
    list.replaceChildren();
    s.mods.forEach((pref, idx) => {
      const meta = HOME_MODULE_META.find((m) => m.id === pref.id);
      const row = mk('div', `module-pref-row${pref.visible ? '' : ' is-hidden'}`);
      row.dataset.moduleId = pref.id;

      const handle = mk('span', 'module-drag-handle', '⋮⋮');
      handle.title = '按住上下拖拽排序';

      const cb = mk('input');
      cb.type = 'checkbox';
      cb.checked = pref.visible;
      cb.title = `显示或隐藏「${meta?.label ?? pref.id}」`;
      evOn(cb, 'change', () => {
        const next = s.mods.map((item) => (item.id === pref.id ? { ...item, visible: cb.checked } : item));
        if (next.every((item) => !item.visible)) {
          cb.checked = true;
          toast('至少保留 1 个首页模块可见');
          return;
        }
        persistModulePrefs(next);
      });

      const label = mk('span', 'module-pref-label', meta?.label ?? pref.id);
      label.title = meta?.desc ?? '';

      const upBtn = mkBtn('micro-btn', '↑', idx === 0);
      upBtn.title = '上移';
      evOn(upBtn, 'click', () => {
        const next = [...s.mods];
        const [item] = next.splice(idx, 1);
        next.splice(idx - 1, 0, item);
        persistModulePrefs(next);
      });

      const downBtn = mkBtn('micro-btn', '↓', idx === s.mods.length - 1);
      downBtn.title = '下移';
      evOn(downBtn, 'click', () => {
        const next = [...s.mods];
        const [item] = next.splice(idx, 1);
        next.splice(idx + 1, 0, item);
        persistModulePrefs(next);
      });

      evOn(handle, 'pointerdown', (ev) => {
        if (ev.button !== 0) return;
        ev.preventDefault();
        const rows = Array.from(list.querySelectorAll<HTMLElement>('.module-pref-row'));
        const metrics = rows.map((el) => {
          const rect = el.getBoundingClientRect();
          return { id: el.dataset.moduleId ?? '', top: rect.top, height: rect.height };
        });
        const snapshot = createVerticalDragSnapshot(metrics, pref.id, ev.clientY - row.getBoundingClientRect().top);
        if (snapshot.sourceIndex < 0) return;

        dragActive = true;
        list.classList.add('drag-active');
        row.classList.add('dragging');
        handle.setPointerCapture(ev.pointerId);
        const startY = ev.clientY;
        let lastOrder = snapshot.rows.map((r) => r.id);
        const scroller = byId('settings-drawer-body');

        const onMove = (moveEv: PointerEvent) => {
          const dy = moveEv.clientY - startY;
          row.style.setProperty('--drag-y', `${dy}px`);
          const res = resolveVerticalDrag(snapshot, dy);
          lastOrder = res.order;
          rows.forEach((el, rIdx) => {
            if (rIdx !== snapshot.sourceIndex) el.style.setProperty('--drag-shift', `${res.shifts[rIdx] ?? 0}px`);
          });
          if (scroller) {
            const box = scroller.getBoundingClientRect();
            const delta = edgeScrollDelta({ pointerY: moveEv.clientY, top: box.top, bottom: box.bottom });
            if (delta !== 0) scroller.scrollTop += delta;
          }
        };

        const cleanup = () => {
          dragActive = false;
          list.classList.remove('drag-active');
          row.classList.remove('dragging');
          rows.forEach((el) => {
            el.style.removeProperty('--drag-y');
            el.style.removeProperty('--drag-shift');
          });
          handle.removeEventListener('pointermove', onMove);
          handle.removeEventListener('pointerup', onUp);
          handle.removeEventListener('pointercancel', onUp);
          persistModulePrefs(reorderHomeModules(s.mods, lastOrder));
        };

        const onUp = () => cleanup();
        evOn(handle, 'pointermove', onMove);
        evOn(handle, 'pointerup', onUp);
        evOn(handle, 'pointercancel', onUp);
      });

      row.append(handle, cb, label, upBtn, downBtn);
      list.append(row);
    });
  };

  onClick('btn-reset-modules', () => {
    persistModulePrefs(DEFAULT_HOME_MODULE_PREFS.map((m) => ({ ...m })));
    toast('已恢复默认模块排序');
  });

  return { isHeatmapHidden, applyHomeModulesLayout, renderModulePrefsList };
}

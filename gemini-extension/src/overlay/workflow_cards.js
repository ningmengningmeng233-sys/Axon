// @ts-check
/// <reference path="./overlay.d.ts" />
// 故障隔离的非审批工作流卡片模块：实时进度步骤卡（按 seq 单调合并）+ 可点击偏好决策卡（严守 isTrusted 与防双击）

import { getLang } from "../i18n.js";
import { el } from "../renderers.js";

const MAX_PROGRESS_STEPS = 12;
const MAX_CUSTOM_TEXT_LEN = 1000;
const VALID_STEP_STATUSES = new Set(["pending", "in_progress", "done", "skipped", "failed"]);

export const WORKFLOW_CARD_CSS = `
.axon-wf-card{width:100%;max-width:460px;margin:0 auto;border-radius:14px;border:1px solid rgba(148,163,184,.24);background:rgba(18,22,30,.94);color:#eef2f7;box-shadow:0 10px 28px rgba(0,0,0,.32);padding:10px 12px;font-family:system-ui,-apple-system,sans-serif;font-size:12.5px;line-height:1.45;box-sizing:border-box;pointer-events:auto;}
.gb-root[data-theme="light"] .axon-wf-card{background:rgba(255,255,255,.96);color:#172033;border-color:rgba(15,23,42,.14);box-shadow:0 8px 24px rgba(15,23,42,.12);}
.axon-wf-head{display:flex;align-items:center;justify-content:space-between;gap:8px;}
.axon-wf-title-wrap{display:flex;align-items:center;gap:6px;min-width:0;flex:1;}
.axon-wf-title{font-weight:600;font-size:12.5px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
.axon-wf-badge{display:inline-flex;align-items:center;padding:1px 7px;border-radius:999px;font-size:10.5px;font-weight:600;background:rgba(59,130,246,.18);color:#93c5fd;border:1px solid rgba(59,130,246,.32);white-space:nowrap;}
.gb-root[data-theme="light"] .axon-wf-badge{background:rgba(37,99,235,.1);color:#1d4ed8;border-color:rgba(37,99,235,.22);}
.axon-wf-non-approval{background:rgba(16,185,129,.16);color:#6ee7b7;border-color:rgba(16,185,129,.34);}
.gb-root[data-theme="light"] .axon-wf-non-approval{background:rgba(5,150,105,.1);color:#047857;border-color:rgba(5,150,105,.24);}
.axon-wf-toggle{border:1px solid rgba(148,163,184,.28);background:transparent;color:inherit;border-radius:7px;padding:2px 8px;font-size:11px;cursor:pointer;}
.axon-wf-focus{margin-top:4px;font-size:11.5px;opacity:.82;}
.axon-wf-steps{list-style:none;margin:8px 0 0;padding:0;display:flex;flex-direction:column;gap:4px;}
.axon-wf-step{display:flex;align-items:center;gap:7px;font-size:12px;}
.axon-wf-dot{width:8px;height:8px;border-radius:50%;flex:0 0 8px;background:#64748b;}
.axon-wf-step[data-status="in_progress"] .axon-wf-dot{background:#3b82f6;box-shadow:0 0 0 3px rgba(59,130,246,.22);}
.axon-wf-step[data-status="done"] .axon-wf-dot{background:#10b981;}
.axon-wf-step[data-status="failed"] .axon-wf-dot{background:#ef4444;}
.axon-wf-step[data-status="skipped"] .axon-wf-dot{background:#94a3b8;opacity:.55;}
.axon-wf-step[data-status="done"] .axon-wf-step-title{opacity:.78;}
.axon-wf-question{margin:7px 0 8px;font-size:12.5px;font-weight:500;}
.axon-wf-options{display:flex;flex-wrap:wrap;gap:6px;margin-bottom:8px;}
.axon-wf-opt{border:1px solid rgba(148,163,184,.3);background:rgba(148,163,184,.08);color:inherit;border-radius:8px;padding:5px 10px;font-size:12px;cursor:pointer;text-align:left;transition:border-color .12s ease,background-color .12s ease;}
.axon-wf-opt[aria-pressed="true"]{border-color:#3b82f6;background:rgba(59,130,246,.22);color:#eff6ff;}
.gb-root[data-theme="light"] .axon-wf-opt[aria-pressed="true"]{background:rgba(37,99,235,.14);color:#1e3a8a;}
.axon-wf-opt:disabled,.axon-wf-btn:disabled{opacity:.52;cursor:not-allowed;}
.axon-wf-custom{width:100%;box-sizing:border-box;border-radius:8px;border:1px solid rgba(148,163,184,.3);background:rgba(15,23,42,.35);color:inherit;padding:6px 8px;font-size:12px;margin-bottom:8px;}
.gb-root[data-theme="light"] .axon-wf-custom{background:#f8fafc;}
.axon-wf-actions{display:flex;align-items:center;justify-content:flex-end;gap:6px;}
.axon-wf-btn{border:1px solid rgba(148,163,184,.3);background:transparent;color:inherit;border-radius:8px;padding:5px 11px;font-size:12px;font-weight:500;cursor:pointer;}
.axon-wf-btn-primary{border-color:#2563eb;background:#2563eb;color:#fff;}
.axon-wf-err{margin-top:5px;font-size:11.5px;color:#f87171;}
`;

/**
 * 规范化步骤状态。
 * @param {unknown} raw
 * @returns {"pending" | "in_progress" | "done" | "skipped" | "failed"}
 */
function normalizeStepStatus(raw) {
  const s = String(raw ?? "").trim().toLowerCase();
  if (VALID_STEP_STATUSES.has(s)) {
    return /** @type {"pending" | "in_progress" | "done" | "skipped" | "failed"} */ (s);
  }
  if (s === "running" || s === "active") return "in_progress";
  if (s === "completed" || s === "complete" || s === "ok") return "done";
  return "pending";
}

/**
 * 按单调递增 `seq` 合并进度快照：低序号绝不覆盖高序号，步骤截断至 12 项。
 * @param {WorkflowProgressState | null} current
 * @param {unknown} rawIncoming
 * @returns {WorkflowProgressState | null}
 */
export function mergeProgressBySeq(current, rawIncoming) {
  if (!rawIncoming || typeof rawIncoming !== "object" || Array.isArray(rawIncoming)) {
    return current;
  }
  const inc = /** @type {Record<string, unknown>} */ (rawIncoming);
  const hasSeq = inc.seq !== undefined && inc.seq !== null && Number.isFinite(Number(inc.seq));
  const incomingSeq = hasSeq ? Math.floor(Number(inc.seq)) : current ? current.seq : 0;

  if (current && incomingSeq < current.seq) {
    return current;
  }
  if (inc.cleared === true || inc.active === false) {
    return null;
  }

  /** @type {WorkflowProgressStep[]} */
  const steps = [];
  if (Array.isArray(inc.steps)) {
    for (const item of inc.steps) {
      if (steps.length >= MAX_PROGRESS_STEPS) break;
      if (!item || typeof item !== "object") continue;
      const rec = /** @type {Record<string, unknown>} */ (item);
      const title = typeof rec.title === "string" ? rec.title.trim().slice(0, 140) : "";
      if (!title) continue;
      steps.push({ title, status: normalizeStepStatus(rec.status) });
    }
  }

  const title = typeof inc.title === "string" ? inc.title.trim().slice(0, 120) : (current?.title ?? "");
  const focus = typeof inc.focus === "string" ? inc.focus.trim().slice(0, 180) : (current?.focus ?? "");
  if (steps.length === 0 && !title && !focus) {
    return null;
  }

  return {
    id: typeof inc.id === "string" ? inc.id.trim() : current?.id,
    seq: incomingSeq,
    title,
    focus,
    steps: steps.length > 0 ? steps : (current?.steps ?? []),
    active: true,
    updatedAt: typeof inc.updatedAt === "string" ? inc.updatedAt : undefined,
  };
}

/**
 * 规范化单个偏好决策卡。
 * @param {unknown} raw
 * @returns {WorkflowChoicePrompt | null}
 */
function normalizeChoicePrompt(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = /** @type {Record<string, unknown>} */ (raw);
  const rawId = obj.choiceId ?? obj.choice_id ?? obj.id;
  if (typeof rawId !== "string" || !rawId.trim()) return null;
  const choiceId = rawId.trim();
  const status = String(obj.status ?? "pending").trim().toLowerCase();
  if (status !== "pending") return null;

  const rawVersion = obj.version ?? 0;
  const version = Number.isInteger(Number(rawVersion)) && Number(rawVersion) >= 0 ? Number(rawVersion) : 0;

  let question = typeof obj.question === "string" ? obj.question.trim() : "";
  let multiSelect = Boolean(obj.multiSelect ?? obj.multi_select);
  let rawOptions = Array.isArray(obj.options) ? obj.options : [];

  if (rawOptions.length === 0 && Array.isArray(obj.questions) && obj.questions.length > 0) {
    const firstQ = /** @type {Record<string, unknown>} */ (obj.questions[0] ?? {});
    if (!question && typeof firstQ.question === "string") question = firstQ.question.trim();
    if (!multiSelect) multiSelect = Boolean(firstQ.multiSelect ?? firstQ.multi_select);
    if (Array.isArray(firstQ.options)) rawOptions = firstQ.options;
  }

  /** @type {WorkflowChoiceOption[]} */
  const options = [];
  const seen = new Set();
  for (const opt of rawOptions) {
    if (options.length >= 16) break;
    if (typeof opt === "string") {
      const val = opt.trim().slice(0, 240);
      if (!val || seen.has(val)) continue;
      seen.add(val);
      options.push({ value: val, label: val });
    } else if (opt && typeof opt === "object") {
      const rec = /** @type {Record<string, unknown>} */ (opt);
      const val = String(rec.value ?? rec.id ?? rec.label ?? "").trim().slice(0, 240);
      const label = String(rec.label ?? rec.value ?? "").trim().slice(0, 240);
      if (!val || !label || seen.has(val)) continue;
      seen.add(val);
      const desc = typeof rec.description === "string" ? rec.description.trim().slice(0, 200) : undefined;
      options.push({ value: val, label, ...(desc ? { description: desc } : {}) });
    }
  }

  const title = typeof obj.title === "string" ? obj.title.trim().slice(0, 120) : "";
  const allowCustom = obj.allowCustom !== false && obj.allow_custom !== false;
  if (!question && !title && options.length === 0) return null;

  return {
    choiceId,
    version,
    title,
    question: question || title,
    options,
    multiSelect,
    allowCustom,
    status: "pending",
    createdAt: typeof obj.createdAt === "string" ? obj.createdAt : undefined,
  };
}

/**
 * 创建故障隔离的工作流进度与偏好选择卡控制器。
 * @param {OverlayContext} ctx
 * @returns {WorkflowCardsController}
 */
export function createWorkflowCardsController(ctx) {
  const ac = new AbortController();
  let destroyed = false;
  let polling = false;
  let progressCollapsed = false;

  /** @type {WorkflowProgressState | null} */
  let progress = null;
  /** @type {WorkflowChoicePrompt[]} */
  let choices = [];

  /** @type {Map<string, Set<string>>} */
  const selectedByKey = new Map();
  /** @type {Map<string, string>} */
  const customByKey = new Map();
  /** @type {Map<string, string>} */
  const errorByKey = new Map();
  /** @type {Set<string>} */
  const inFlightKeys = new Set();
  /** @type {Set<string>} */
  const completedKeys = new Set();

  /** @param {string} choiceId @param {number} version */
  const choiceKey = (choiceId, version) => `${choiceId}:${version}`;

  /** @param {Event | null | undefined} ev */
  const isStrictlyTrusted = (ev) => {
    if (!ev || ev.isTrusted === false) return false;
    return ctx.isTrustedClick(ev);
  };

  /** @param {unknown} snapshot */
  function applyWorkflowSnapshot(snapshot) {
    if (destroyed) return;
    try {
      if (!snapshot || typeof snapshot !== "object") return;
      const snap = /** @type {Record<string, unknown>} */ (snapshot);
      let changed = false;

      if (Object.prototype.hasOwnProperty.call(snap, "progress")) {
        const nextProg = snap.progress === null ? null : mergeProgressBySeq(progress, snap.progress);
        if (JSON.stringify(nextProg) !== JSON.stringify(progress)) {
          progress = nextProg;
          changed = true;
        }
      }

      if (Array.isArray(snap.choices)) {
        /** @type {WorkflowChoicePrompt[]} */
        const nextChoices = [];
        for (const item of snap.choices) {
          const norm = normalizeChoicePrompt(item);
          if (!norm) continue;
          if (completedKeys.has(choiceKey(norm.choiceId, norm.version))) continue;
          nextChoices.push(norm);
        }
        if (JSON.stringify(nextChoices) !== JSON.stringify(choices)) {
          choices = nextChoices;
          changed = true;
        }
      } else if (snap.choice && typeof snap.choice === "object") {
        const norm = normalizeChoicePrompt(snap.choice);
        const nextChoices = norm && !completedKeys.has(choiceKey(norm.choiceId, norm.version)) ? [norm] : [];
        if (JSON.stringify(nextChoices) !== JSON.stringify(choices)) {
          choices = nextChoices;
          changed = true;
        }
      }

      if (changed && !destroyed) {
        ctx.renderTop();
      }
    } catch {
      // 故障隔离：工作流快照解析异常绝不外泄影响主浮层
    }
  }

  async function pollWorkflowState() {
    if (destroyed || polling || typeof ctx.transport?.getWorkflowState !== "function") return;
    polling = true;
    try {
      const snapshot = await ctx.transport.getWorkflowState();
      if (!destroyed && !ac.signal.aborted) {
        applyWorkflowSnapshot(snapshot);
      }
    } catch {
      // 后端不支持或瞬断时静默降级，绝不中断主流程
    } finally {
      polling = false;
    }
  }

  /** @param {WorkflowChoicePrompt} prompt */
  async function submitChoice(prompt) {
    const key = choiceKey(prompt.choiceId, prompt.version);
    if (destroyed || inFlightKeys.has(key) || completedKeys.has(key)) return;
    if (typeof ctx.transport?.answerWorkflowChoice !== "function") return;

    const selectedValues = [...(selectedByKey.get(key) ?? [])];
    const customText = String(customByKey.get(key) ?? "").trim().slice(0, MAX_CUSTOM_TEXT_LEN);
    const en = getLang() === "en";
    if (selectedValues.length === 0 && !customText) {
      errorByKey.set(key, en ? "Select an option or enter text." : "请先选择一项或输入说明。");
      ctx.renderTop();
      return;
    }

    inFlightKeys.add(key);
    errorByKey.delete(key);
    ctx.renderTop();

    try {
      await ctx.transport.answerWorkflowChoice({
        choiceId: prompt.choiceId,
        version: prompt.version,
        selectedValues,
        ...(customText ? { customText } : {}),
      });
      if (destroyed) return;
      completedKeys.add(key);
      choices = choices.filter((c) => choiceKey(c.choiceId, c.version) !== key);
      selectedByKey.delete(key);
      customByKey.delete(key);
      errorByKey.delete(key);
      ctx.showToast?.(en ? "Preference submitted" : "已提交偏好选择", "ok");
    } catch (caught) {
      if (destroyed) return;
      const err = /** @type {{ message?: string }} */ (caught ?? {});
      errorByKey.set(key, err.message || (en ? "Submit failed" : "提交失败，请重试"));
    } finally {
      inFlightKeys.delete(key);
      if (!destroyed) ctx.renderTop();
    }
  }

  /** @param {WorkflowChoicePrompt} prompt */
  async function cancelChoice(prompt) {
    const key = choiceKey(prompt.choiceId, prompt.version);
    if (destroyed || inFlightKeys.has(key) || completedKeys.has(key)) return;
    if (typeof ctx.transport?.cancelWorkflowChoice !== "function") return;

    const en = getLang() === "en";
    inFlightKeys.add(key);
    errorByKey.delete(key);
    ctx.renderTop();

    try {
      await ctx.transport.cancelWorkflowChoice(prompt.choiceId);
      if (destroyed) return;
      completedKeys.add(key);
      choices = choices.filter((c) => choiceKey(c.choiceId, c.version) !== key);
      selectedByKey.delete(key);
      customByKey.delete(key);
      errorByKey.delete(key);
    } catch (caught) {
      if (destroyed) return;
      const err = /** @type {{ message?: string }} */ (caught ?? {});
      errorByKey.set(key, err.message || (en ? "Cancel failed" : "取消失败"));
    } finally {
      inFlightKeys.delete(key);
      if (!destroyed) ctx.renderTop();
    }
  }

  /** @returns {HTMLElement | null} */
  function renderProgressCard() {
    if (!progress || !progress.active) return null;
    const en = getLang() === "en";
    const doneCount = progress.steps.filter((s) => s.status === "done").length;
    const totalCount = progress.steps.length;

    const card = el("section", {
      class: "axon-wf-card axon-wf-progress",
      "data-axon-workflow-progress": "1",
      "data-seq": String(progress.seq),
    });

    const toggleBtn = el("button", {
      type: "button",
      class: "axon-wf-toggle",
      "data-axon-wf-action": "toggle-progress",
      "aria-expanded": String(!progressCollapsed),
      text: progressCollapsed ? (en ? "Expand" : "展开") : (en ? "Collapse" : "收起"),
    });
    toggleBtn.addEventListener(
      "click",
      (ev) => {
        if (!isStrictlyTrusted(ev)) return;
        ev.stopPropagation?.();
        progressCollapsed = !progressCollapsed;
        ctx.renderTop();
      },
      { signal: ac.signal }
    );

    const head = el("div", { class: "axon-wf-head" }, [
      el("div", { class: "axon-wf-title-wrap" }, [
        el("span", { class: "axon-wf-title", text: progress.title || (en ? "Task Progress" : "实时进度") }),
        totalCount > 0 ? el("span", { class: "axon-wf-badge", text: `${doneCount}/${totalCount}` }) : null,
      ]),
      toggleBtn,
    ]);
    card.append(head);

    if (progress.focus) {
      card.append(el("div", { class: "axon-wf-focus", text: progress.focus }));
    }

    if (!progressCollapsed && totalCount > 0) {
      const list = el("ul", { class: "axon-wf-steps" });
      for (const step of progress.steps) {
        list.append(
          el("li", { class: "axon-wf-step", "data-status": step.status }, [
            el("span", { class: "axon-wf-dot", "aria-hidden": "true" }),
            el("span", { class: "axon-wf-step-title", text: step.title }),
          ])
        );
      }
      card.append(list);
    }

    return card;
  }

  /** @param {WorkflowChoicePrompt} prompt @returns {HTMLElement} */
  function renderChoiceCard(prompt) {
    const en = getLang() === "en";
    const key = choiceKey(prompt.choiceId, prompt.version);
    const busy = inFlightKeys.has(key);
    const selected = selectedByKey.get(key) ?? new Set();
    const customDraft = customByKey.get(key) ?? "";
    const errText = errorByKey.get(key) ?? "";

    const card = el("section", {
      class: "axon-wf-card axon-wf-choice",
      "data-axon-workflow-choice": prompt.choiceId,
      "data-choice-version": String(prompt.version),
    });

    card.append(
      el("div", { class: "axon-wf-head" }, [
        el("div", { class: "axon-wf-title-wrap" }, [
          el("span", {
            class: "axon-wf-badge axon-wf-non-approval",
            "data-axon-non-approval-badge": "1",
            text: en ? "Preference Only · Not Approval" : "非审批 · 仅偏好选择",
          }),
          prompt.title ? el("span", { class: "axon-wf-title", text: prompt.title }) : null,
        ]),
      ])
    );

    if (prompt.question) {
      card.append(el("div", { class: "axon-wf-question", text: prompt.question }));
    }

    if (prompt.options.length > 0) {
      const optBox = el("div", { class: "axon-wf-options" });
      for (const opt of prompt.options) {
        const isSelected = selected.has(opt.value);
        const optBtn = el("button", {
          type: "button",
          class: "axon-wf-opt",
          "data-axon-wf-option": opt.value,
          "aria-pressed": String(isSelected),
          text: opt.label,
        });
        /** @type {HTMLButtonElement} */ (optBtn).disabled = busy;
        optBtn.addEventListener(
          "click",
          (ev) => {
            if (!isStrictlyTrusted(ev) || inFlightKeys.has(key)) return;
            ev.stopPropagation?.();
            const cur = new Set(selectedByKey.get(key) ?? []);
            if (prompt.multiSelect) {
              if (cur.has(opt.value)) cur.delete(opt.value);
              else cur.add(opt.value);
            } else {
              cur.clear();
              cur.add(opt.value);
            }
            selectedByKey.set(key, cur);
            errorByKey.delete(key);
            ctx.renderTop();
          },
          { signal: ac.signal }
        );
        optBox.append(optBtn);
      }
      card.append(optBox);
    }

    if (prompt.allowCustom) {
      const input = /** @type {HTMLInputElement} */ (
        el("input", {
          type: "text",
          class: "axon-wf-custom",
          "data-field": `wf_custom_${prompt.choiceId.replace(/[^a-zA-Z0-9_-]/g, "")}`,
          placeholder: en ? "Optional custom preference..." : "可选自定义补充说明…",
          maxlength: String(MAX_CUSTOM_TEXT_LEN),
        })
      );
      input.value = customDraft;
      input.disabled = busy;
      input.addEventListener(
        "input",
        () => {
          customByKey.set(key, input.value);
          errorByKey.delete(key);
        },
        { signal: ac.signal }
      );
      card.append(input);
    }

    const cancelBtn = /** @type {HTMLButtonElement} */ (
      el("button", {
        type: "button",
        class: "axon-wf-btn",
        "data-axon-wf-action": "cancel-choice",
        text: en ? "Dismiss" : "取消",
      })
    );
    cancelBtn.disabled = busy;
    cancelBtn.addEventListener(
      "click",
      (ev) => {
        if (!isStrictlyTrusted(ev)) return;
        ev.stopPropagation?.();
        cancelChoice(prompt);
      },
      { signal: ac.signal }
    );

    const submitBtn = /** @type {HTMLButtonElement} */ (
      el("button", {
        type: "button",
        class: "axon-wf-btn axon-wf-btn-primary",
        "data-axon-wf-action": "submit-choice",
        text: busy ? (en ? "Submitting..." : "提交中…") : (en ? "Confirm Choice" : "确认选择"),
      })
    );
    submitBtn.disabled = busy;
    submitBtn.addEventListener(
      "click",
      (ev) => {
        if (!isStrictlyTrusted(ev)) return;
        ev.stopPropagation?.();
        submitChoice(prompt);
      },
      { signal: ac.signal }
    );

    card.append(el("div", { class: "axon-wf-actions" }, [cancelBtn, submitBtn]));
    if (errText) {
      card.append(el("div", { class: "axon-wf-err", text: errText }));
    }

    return card;
  }

  /** @returns {HTMLElement[]} */
  function renderCards() {
    if (destroyed) return [];
    try {
      /** @type {HTMLElement[]} */
      const nodes = [];
      const progNode = renderProgressCard();
      if (progNode) nodes.push(progNode);
      for (const ch of choices) {
        nodes.push(renderChoiceCard(ch));
      }
      return nodes;
    } catch {
      return [];
    }
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    try {
      ac.abort();
    } catch {}
    inFlightKeys.clear();
    selectedByKey.clear();
    customByKey.clear();
    errorByKey.clear();
    progress = null;
    choices = [];
  }

  return {
    pollWorkflowState,
    applyWorkflowSnapshot,
    renderCards,
    destroy,
  };
}

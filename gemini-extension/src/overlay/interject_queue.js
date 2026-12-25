// @ts-check
/// <reference path="./overlay.d.ts" />
// 主人中途插话队列（note / steer）、待发粒子动画与插话抽屉视图渲染

import { t as tr } from "../i18n.js";
import { el, formatAction, formatTime } from "../renderers.js";
import { isHomeUrlPath, prefersReducedMotion } from "./icons_and_utils.js";
import { ACTIVATE_MORPH_MS, OWNER_NOTE_STATUS_META } from "./overlay_bus.js";

/**
 * 创建插话队列与微动效控制器。
 * @param {OverlayContext} ctx
 */
export function createInterjectQueue(ctx) {
  const { state, transport, topRoot, bottomRoot, bottomHost, particleLayer } = ctx;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let activateMorphTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let noteDecrementTimer = null;
  /** @type {ReturnType<typeof setTimeout> | null} */
  let dotAbsorbTimer = null;

  function triggerActivateMorph() {
    if (prefersReducedMotion()) return;
    state.activateMorph = { startedAt: performance.now(), durationMs: ACTIVATE_MORPH_MS };
    if (activateMorphTimer) clearTimeout(activateMorphTimer);
    activateMorphTimer = setTimeout(() => {
      state.activateMorph = null;
      activateMorphTimer = null;
      if (!ctx.isDestroyed()) ctx.renderBottom(true);
    }, ACTIVATE_MORPH_MS + 40);
  }

  function triggerDotAbsorbFlash() {
    if (ctx.isDestroyed() || prefersReducedMotion()) return;
    state.dotAbsorbUntil = performance.now() + 620;
    if (dotAbsorbTimer) clearTimeout(dotAbsorbTimer);
    dotAbsorbTimer = setTimeout(() => {
      state.dotAbsorbUntil = 0;
      dotAbsorbTimer = null;
      if (!ctx.isDestroyed()) ctx.renderBottom(true);
    }, 640);
    ctx.renderBottom(true);
  }

  /** @param {string} [tone] */
  function launchNoteParticlesToDot(tone = "cobalt") {
    if (ctx.isDestroyed() || prefersReducedMotion()) return;
    const notesBtn = bottomRoot.querySelector('[data-action="open-notes"]');
    const dotEl = bottomRoot.querySelector(".gb-dot");
    if (!notesBtn || !dotEl) return;
    const hostRect = bottomHost.getBoundingClientRect?.();
    const srcRect = notesBtn.getBoundingClientRect?.();
    const dstRect = dotEl.getBoundingClientRect?.();
    if (
      !hostRect ||
      !srcRect ||
      !dstRect ||
      hostRect.width <= 0 ||
      srcRect.width <= 0 ||
      dstRect.width <= 0
    ) {
      return;
    }
    const sx = srcRect.left + srcRect.width / 2 - hostRect.left;
    const sy = srcRect.top + srcRect.height / 2 - hostRect.top;
    const tx = dstRect.left + dstRect.width / 2 - hostRect.left;
    const ty = dstRect.top + dstRect.height / 2 - hostRect.top;
    const dist = Math.hypot(tx - sx, ty - sy);
    if (!Number.isFinite(dist) || dist < 12) return;

    const count = 7;
    let maxEndMs = 0;
    for (let i = 0; i < count; i++) {
      const size = 2.6 + (i % 3) * 0.7;
      const angle = (i / count) * Math.PI * 2 - 0.6;
      const burstR = 8 + (i % 3) * 4.5;
      const bx = sx + Math.cos(angle) * burstR;
      const by = sy + Math.sin(angle) * burstR;
      const arcLift = (i % 2 === 0 ? -1 : 1) * (10 + (i % 3) * 5);
      const mx = (sx + tx) * 0.5 + (i - 3) * 6;
      const my = (sy + ty) * 0.5 + arcLift;
      const delay = i * 42;
      const dur = 860 + (i % 3) * 85;
      if (delay + dur > maxEndMs) maxEndMs = delay + dur;

      const p = el("span", {
        class: "gb-note-particle",
        "data-tone": tone === "warn" ? "warn" : "cobalt",
      });
      p.style.width = `${size}px`;
      p.style.height = `${size}px`;
      p.style.setProperty("--sx", `${(sx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--sy", `${(sy - size / 2).toFixed(1)}px`);
      p.style.setProperty("--bx", `${(bx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--by", `${(by - size / 2).toFixed(1)}px`);
      p.style.setProperty("--mx", `${(mx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--my", `${(my - size / 2).toFixed(1)}px`);
      p.style.setProperty("--tx", `${(tx - size / 2).toFixed(1)}px`);
      p.style.setProperty("--ty", `${(ty - size / 2).toFixed(1)}px`);
      p.style.setProperty("--delay", `${delay}ms`);
      p.style.setProperty("--dur", `${dur}ms`);
      particleLayer.append(p);
      setTimeout(() => p.remove(), delay + dur + 80);
    }
    setTimeout(() => triggerDotAbsorbFlash(), Math.max(420, maxEndMs - 140));
  }

  /**
   * @param {number} actualCount
   * @param {boolean} hasSteer
   * @returns {number}
   */
  function syncNoteCountDisplay(actualCount, hasSteer) {
    if (hasSteer) state.noteCountTone = "warn";
    else if (actualCount > 0) state.noteCountTone = "cobalt";

    if (state.noteCountDisplay === null || prefersReducedMotion()) {
      if (noteDecrementTimer) clearTimeout(noteDecrementTimer);
      noteDecrementTimer = null;
      state.noteCountDisplay = actualCount;
      return state.noteCountDisplay;
    }

    if (actualCount >= state.noteCountDisplay) {
      if (noteDecrementTimer) clearTimeout(noteDecrementTimer);
      noteDecrementTimer = null;
      state.noteCountDisplay = actualCount;
      return state.noteCountDisplay;
    }

    if (!noteDecrementTimer) {
      const stepDown = () => {
        noteDecrementTimer = null;
        if (ctx.isDestroyed()) return;
        const latestQueued = (Array.isArray(state.dashboard?.ownerNotes) ? state.dashboard.ownerNotes : []).filter(
          (/** @type {OverlayOwnerNote} */ n) => n.status === "queued"
        );
        const target = latestQueued.length;
        if (state.noteCountDisplay === null || state.noteCountDisplay <= target) {
          state.noteCountDisplay = target;
          return;
        }
        const nextVal = state.noteCountDisplay - 1;
        state.noteCountDisplay = nextVal;
        state.noteCountTickAt = performance.now();
        const hitZero = nextVal === 0 && target === 0;
        const particleTone = state.noteCountTone;
        if (hitZero) {
          launchNoteParticlesToDot(particleTone);
        }
        ctx.renderBottom(true);
        if (nextVal > target) {
          noteDecrementTimer = setTimeout(stepDown, 260);
        }
      };
      noteDecrementTimer = setTimeout(stepDown, 220);
    }
    return state.noteCountDisplay;
  }

  async function submitEnqueueNote() {
    const text = (state.noteDraft ?? "").trim();
    if (!text || state.noteSubmitting || typeof transport.enqueueNote !== "function") return;
    state.noteSubmitting = true;
    ctx.renderTop();
    try {
      const curPath = location.pathname || "/";
      const curSess = ctx.currentChatSession(state.dashboard);
      const useSessionScope = Boolean(!isHomeUrlPath(curPath) && curSess && state.noteScope !== "global");
      const targetCid = useSessionScope
        ? curSess.cid || state.selectedConnectionId || state.dashboard?.connections?.[0]?.id || "*"
        : state.noteCid || "*";
      const opts = useSessionScope ? { sessionPath: curPath, scope: "session" } : { scope: "global" };
      await transport.enqueueNote(text, state.noteMode, targetCid, opts);
      state.noteDraft = "";
      ctx.showToast(
        state.noteMode === "steer"
          ? tr("overlay.toastSteerSent")
          : useSessionScope
            ? tr("overlay.toastNoteSessionQueued")
            : tr("overlay.toastNoteGlobalQueued"),
        "ok"
      );
      await ctx.refreshAll(false, true);
    } catch (caught) {
      const error = /** @type {Error & { message?: string }} */ (caught);
      ctx.showToast(error?.message || tr("overlay.errSendNoteFailed"), "error");
    } finally {
      state.noteSubmitting = false;
      ctx.renderAll();
    }
  }

  /** @param {string} noteId */
  async function submitCancelNote(noteId) {
    if (!noteId || state.cancellingNoteIds.has(noteId) || typeof transport.cancelNote !== "function") return;
    state.cancellingNoteIds.add(noteId);
    ctx.renderTop();
    try {
      const res = await transport.cancelNote(noteId);
      ctx.showToast(res?.note ? tr("overlay.toastNoteCancelled") : tr("overlay.toastNoteAlreadyDone"));
      await ctx.refreshAll(false, true);
    } catch (caught) {
      const error = /** @type {Error & { message?: string }} */ (caught);
      ctx.showToast(error?.message || tr("overlay.errCancelNoteFailed"), "error");
    } finally {
      state.cancellingNoteIds.delete(noteId);
      ctx.renderAll();
    }
  }

  /** @param {OverlayDashboard} dash */
  function renderNotesDrawerBody(dash) {
    const notes = Array.isArray(dash.ownerNotes) ? dash.ownerNotes : [];
    const connections = Array.isArray(dash.connections) ? dash.connections : [];
    const mode = state.noteMode === "steer" ? "steer" : "note";
    const submitting = state.noteSubmitting;

    const wrap = el("div", { class: "gb-notes-wrap" });

    const modeNoteBtn = el("button", {
      type: "button",
      class: "gb-notes-seg-btn",
      "data-mode": "note",
      "aria-pressed": String(mode === "note"),
      disabled: submitting,
      text: tr("overlay.noteModeNote"),
    });
    const modeSteerBtn = el("button", {
      type: "button",
      class: "gb-notes-seg-btn",
      "data-mode": "steer",
      "aria-pressed": String(mode === "steer"),
      disabled: submitting,
      text: tr("overlay.noteModeSteer"),
    });
    modeNoteBtn.addEventListener("click", () => {
      state.noteMode = "note";
      ctx.renderTop();
    });
    modeSteerBtn.addEventListener("click", () => {
      state.noteMode = "steer";
      ctx.renderTop();
    });

    const curPath = location.pathname || "/";
    const curSess = ctx.currentChatSession(dash);
    const canScopeSession = Boolean(!isHomeUrlPath(curPath) && curSess);
    const effectiveScope = canScopeSession && state.noteScope !== "global" ? "session" : "global";

    const scopeSeg = canScopeSession
      ? (() => {
          const sessBtn = el("button", {
            type: "button",
            class: "gb-notes-seg-btn",
            "data-scope": "session",
            "aria-pressed": String(effectiveScope === "session"),
            disabled: submitting,
            text: tr("overlay.noteScopeSession"),
          });
          const globalBtn = el("button", {
            type: "button",
            class: "gb-notes-seg-btn",
            "data-scope": "global",
            "aria-pressed": String(effectiveScope === "global"),
            disabled: submitting,
            text: tr("overlay.noteScopeGlobal"),
          });
          sessBtn.addEventListener("click", () => {
            state.noteScope = "session";
            ctx.renderTop();
          });
          globalBtn.addEventListener("click", () => {
            state.noteScope = "global";
            ctx.renderTop();
          });
          return el("div", { class: "gb-notes-seg", role: "group", "aria-label": tr("overlay.noteScopeAria") }, [sessBtn, globalBtn]);
        })()
      : null;

    const visibleNotes = notes.filter((/** @type {OverlayOwnerNote} */ n) => {
      if (n.scope === "session" && n.sessionPath && !isHomeUrlPath(curPath)) {
        return n.sessionPath === curPath;
      }
      return true;
    });
    const queuedCount = visibleNotes.filter((/** @type {OverlayOwnerNote} */ n) => n.status === "queued").length;
    wrap.append(
      el("div", { class: "gb-notes-bar" }, [
        el("div", { class: "gb-notes-seg", role: "group", "aria-label": tr("overlay.noteTypeAria") }, [modeNoteBtn, modeSteerBtn]),
        scopeSeg,
        queuedCount > 0 ? el("span", { class: "gb-chip", "data-tone": "cobalt", text: tr("overlay.noteQueuedCount", { count: queuedCount }) }) : null,
      ]),
      el("p", {
        class: "gb-notes-hint",
        "data-mode": mode,
        text: mode === "steer" ? tr("overlay.noteSteerHint") : tr("overlay.noteNormalHint"),
      })
    );

    if (connections.length > 1) {
      const sel = /** @type {HTMLSelectElement} */ (
        el("select", {
          class: "gb-notes-select",
          "aria-label": tr("overlay.noteTargetConnAria"),
          disabled: submitting,
        })
      );
      sel.append(el("option", { value: "*", text: tr("overlay.noteAllConns") }));
      for (const c of connections) {
        sel.append(el("option", { value: c.id, text: c.label || c.id }));
      }
      sel.value = connections.some((/** @type {OverlayConnection} */ c) => c.id === state.noteCid) ? state.noteCid : "*";
      sel.addEventListener("change", () => {
        state.noteCid = sel.value || "*";
      });
      wrap.append(sel);
    }

    const sendBtn = /** @type {HTMLButtonElement} */ (
      el("button", {
        type: "button",
        class: mode === "steer" ? "gb-btn-danger" : "gb-btn-primary",
        "data-action": "gb-note-send",
        disabled: submitting || !state.noteDraft.trim(),
        text: submitting ? tr("overlay.noteSending") : mode === "steer" ? tr("overlay.noteSendSteer") : tr("overlay.noteSendNote"),
      })
    );
    const textarea = /** @type {HTMLTextAreaElement} */ (
      el("textarea", {
        class: "gb-notes-textarea",
        rows: "2",
        "data-gb-note-input": "1",
        disabled: submitting,
        placeholder: mode === "steer" ? tr("overlay.noteSteerPlaceholder") : tr("overlay.noteNormalPlaceholder"),
        "aria-label": tr("overlay.noteInputAria"),
      })
    );
    textarea.value = state.noteDraft;
    textarea.addEventListener("input", () => {
      state.noteDraft = textarea.value;
      sendBtn.disabled = submitting || !textarea.value.trim();
    });
    textarea.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
        ev.preventDefault();
        if (!submitting && textarea.value.trim()) submitEnqueueNote();
      }
    });
    sendBtn.addEventListener("click", () => submitEnqueueNote());

    wrap.append(
      el("div", { class: "gb-notes-composer" }, [
        textarea,
        el("div", { class: "gb-notes-actions" }, [sendBtn]),
      ])
    );

    if (visibleNotes.length === 0) {
      wrap.append(el("div", { class: "gb-empty", text: tr("overlay.noteEmpty") }));
    } else {
      const list = el("div", { class: "gb-notes-list", "aria-label": tr("overlay.noteListAria") });
      const connMap = new Map(connections.map((/** @type {OverlayConnection} */ c) => [c.id, c.label || c.id]));
      for (const note of visibleNotes.slice(0, 10)) {
        const stRaw = /** @type {Record<string, { labelKey: string, tone: string }>} */ (OWNER_NOTE_STATUS_META)[note.status];
        const stMeta = stRaw ? { label: tr(stRaw.labelKey), tone: stRaw.tone } : { label: note.status, tone: "neutral" };
        const isSteer = note.mode === "steer";
        const sender = String(note.from ?? "").trim();
        const isAgentSender = Boolean(sender && sender.toLowerCase() !== "owner");
        const cancelling = state.cancellingNoteIds.has(note.id);
        const tagChildren = [
          el("span", {
            class: "gb-chip",
            "data-tone": isSteer ? "danger" : "neutral",
            text: isSteer ? tr("overlay.noteTagSteer") : tr("overlay.noteTagNote"),
          }),
          el("span", { class: "gb-chip", "data-tone": stMeta.tone, text: stMeta.label }),
        ];
        if (note.scope === "global") {
          tagChildren.push(el("span", { class: "gb-chip", "data-tone": "neutral", text: tr("overlay.noteTagBroadcast") }));
        } else if (note.scope === "session") {
          tagChildren.push(el("span", { class: "gb-chip", "data-tone": "neutral", text: tr("overlay.noteScopeSession") }));
        }
        if (isAgentSender) {
          tagChildren.push(
            el("span", {
              class: "gb-chip",
              "data-tone": "cobalt",
              "data-sender": sender,
              text: tr("overlay.noteFrom", { sender }),
            })
          );
        }
        const row = el(
          "div",
          {
            class: "gb-note-row",
            "data-note-id": note.id,
            "data-status": note.status,
            "data-mode": note.mode,
            "data-from": sender || "owner",
          },
          [
            el("div", { class: "gb-note-head" }, [
              el("div", { class: "gb-note-tags" }, tagChildren),
              el("span", { class: "gb-note-time", text: formatTime(note.createdAt) }),
            ]),
            el("p", { class: "gb-note-text", text: note.text }),
          ]
        );

        const metaParts = [];
        if (note.deliveredTool) metaParts.push(tr("overlay.noteDelivered", { tool: formatAction(note.deliveredTool) }));
        if (note.cid && note.cid !== "*") metaParts.push(tr("overlay.noteConn", { conn: connMap.get(note.cid) || note.cid }));
        if (metaParts.length > 0 || note.status === "queued") {
          const foot = el("div", { class: "gb-note-foot" }, [
            el("span", { class: "gb-note-meta", text: metaParts.join(" · ") }),
          ]);
          if (note.status === "queued" && typeof transport.cancelNote === "function") {
            const cancelBtn = el("button", {
              type: "button",
              class: "gb-btn-ghost",
              "data-action": "gb-note-cancel",
              "data-note-id": note.id,
              disabled: cancelling,
              text: cancelling ? tr("overlay.noteCancelling") : tr("overlay.noteCancel"),
            });
            cancelBtn.addEventListener("click", () => submitCancelNote(note.id));
            foot.append(cancelBtn);
          }
          row.append(foot);
        }
        list.append(row);
      }
      wrap.append(list);
    }
    return wrap;
  }

  function isTypingInNoteInput() {
    const root = /** @type {ShadowRoot | Document | null} */ (topRoot.getRootNode?.());
    const activeEl = root?.activeElement;
    return activeEl?.getAttribute?.("data-gb-note-input") === "1";
  }

  function cleanupTimers() {
    if (activateMorphTimer) {
      clearTimeout(activateMorphTimer);
      activateMorphTimer = null;
    }
    if (noteDecrementTimer) {
      clearTimeout(noteDecrementTimer);
      noteDecrementTimer = null;
    }
    if (dotAbsorbTimer) {
      clearTimeout(dotAbsorbTimer);
      dotAbsorbTimer = null;
    }
  }

  return {
    triggerActivateMorph,
    triggerDotAbsorbFlash,
    launchNoteParticlesToDot,
    syncNoteCountDisplay,
    submitEnqueueNote,
    submitCancelNote,
    renderNotesDrawerBody,
    isTypingInNoteInput,
    cleanupTimers,
  };
}

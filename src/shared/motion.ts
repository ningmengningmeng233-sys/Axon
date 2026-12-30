// Adapted from rein1t/agy-agent-team (MIT)
// Lightweight WAAPI view & layout transitions strictly honoring prefers-reduced-motion.

const EASE_OUT = 'cubic-bezier(0.22, 1, 0.36, 1)';
const DEFAULT_SECTION_DURATION_MS = 180;
const liveEffects = new Set<Animation>();
const elementEffects = new WeakMap<HTMLElement, Animation>();
const envListeners = new Set<() => void>();
let watchingEnv = false;

/** Returns true whenever animations should snap immediately to their end state. */
export function instantMotion(): boolean {
  if (typeof document === 'undefined' || typeof window === 'undefined') return true;
  const docEl = document.documentElement;
  if (!docEl) return true;
  if (docEl.dataset.surface === 'solid-minimal' || docEl.dataset.navigation === 'keyboard') return true;
  if (window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) return true;
  if (window.devicePixelRatio >= 4 || (window.visualViewport?.scale ?? 1) >= 4) return true;
  return false;
}

export function settleActiveMotion(): void {
  for (const anim of [...liveEffects]) {
    anim.cancel();
  }
  liveEffects.clear();
}

function handleEnvChange(): void {
  if (instantMotion()) settleActiveMotion();
  for (const cb of [...envListeners]) cb();
}

function handleVisibilityChange(): void {
  if (document.hidden) settleActiveMotion();
  else handleEnvChange();
}

function handleKeyDown(): void {
  if (document.documentElement?.dataset.navigation === 'keyboard') {
    settleActiveMotion();
  }
}

function ensureEnvironmentWatch(): void {
  if (watchingEnv || typeof window === 'undefined') return;
  watchingEnv = true;
  window.matchMedia?.('(prefers-reduced-motion: reduce)').addEventListener?.('change', handleEnvChange);
  if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
    document.addEventListener('visibilitychange', handleVisibilityChange);
    document.addEventListener('keydown', handleKeyDown, true);
  }
}

export function onMotionEnvironmentChange(listener: () => void): () => void {
  envListeners.add(listener);
  ensureEnvironmentWatch();
  return () => {
    envListeners.delete(listener);
  };
}

function stopElementEffect(el: HTMLElement): void {
  const prev = elementEffects.get(el);
  if (!prev) return;
  prev.cancel();
  elementEffects.delete(el);
  liveEffects.delete(prev);
}

function runTrackedAnimation(
  el: HTMLElement,
  keyframes: Keyframe[],
  options: KeyframeAnimationOptions,
): void {
  stopElementEffect(el);
  const anim = el.animate(keyframes, options);
  elementEffects.set(el, anim);
  liveEffects.add(anim);
  let settled = false;
  const cleanup = () => {
    if (settled) return;
    settled = true;
    if (elementEffects.get(el) === anim) elementEffects.delete(el);
    liveEffects.delete(anim);
  };
  anim.onfinish = cleanup;
  anim.oncancel = cleanup;
}

/** Smooth 160-200ms subtle slide + fade transition for user-triggered view switches. */
export function animateSection(
  panel: HTMLElement,
  backwards = false,
  durationMs = DEFAULT_SECTION_DURATION_MS,
): void {
  ensureEnvironmentWatch();
  if (typeof panel.animate !== 'function' || panel.hidden || instantMotion()) return;
  const safeDuration = Math.max(160, Math.min(200, Math.round(durationMs)));
  const current = elementEffects.has(panel) ? getComputedStyle(panel) : null;
  const offsetPx = backwards ? -8 : 8;
  runTrackedAnimation(
    panel,
    [
      {
        opacity: current?.opacity ?? 0,
        transform: current?.transform && current.transform !== 'none'
          ? current.transform
          : `translate3d(${offsetPx}px, 0, 0)`,
      },
      { opacity: 1, transform: 'none' },
    ],
    { duration: safeDuration, easing: EASE_OUT },
  );
}

/** FLIP surviving sibling rows when list order changes via direct user action. */
export function flipLayout(container: HTMLElement, selector: string, change: () => void): void {
  if (typeof container.animate !== 'function' || instantMotion()) {
    change();
    return;
  }
  const nodes = Array.from(container.querySelectorAll<HTMLElement>(selector)).slice(0, 36);
  const before = nodes.map((node) => node.getBoundingClientRect());
  for (const node of nodes) stopElementEffect(node);
  change();
  const after = nodes.map((node) => node.getBoundingClientRect());
  nodes.forEach((node, idx) => {
    const a = before[idx];
    const b = after[idx];
    if (!a || !b || !a.width || !b.width || b.bottom < 0 || b.top > window.innerHeight) return;
    const dx = a.left - b.left;
    const dy = a.top - b.top;
    if (Math.abs(dx) + Math.abs(dy) < 1) return;
    runTrackedAnimation(
      node,
      [
        { transform: `translate3d(${dx}px, ${dy}px, 0)`, opacity: 0.72 },
        { transform: 'none', opacity: 1 },
      ],
      { duration: 190, easing: EASE_OUT },
    );
  });
}

/**
 * Observe `.view-stage` hidden-attribute flips inside the panel shell so every view switch
 * animates smoothly without modifying router code. Returns a disposer for beforeunload.
 */
export function observeViewStageTransitions(root: ParentNode | null | undefined): () => void {
  if (!root || typeof MutationObserver === 'undefined') return () => {};
  ensureEnvironmentWatch();
  const stages = Array.from(root.querySelectorAll<HTMLElement>('.view-stage'));
  if (stages.length === 0) return () => {};

  const stageOrder = new Map<HTMLElement, number>();
  let activeIndex = -1;
  stages.forEach((el, idx) => {
    stageOrder.set(el, idx);
    if (!el.hidden) activeIndex = idx;
  });

  const observer = new MutationObserver((records) => {
    for (const rec of records) {
      if (rec.type !== 'attributes' || rec.attributeName !== 'hidden') continue;
      const target = rec.target as HTMLElement;
      const wasHidden = rec.oldValue !== null;
      if (!wasHidden || target.hidden) continue;
      const nextIndex = stageOrder.get(target) ?? -1;
      const backwards = activeIndex >= 0 && nextIndex >= 0 && nextIndex < activeIndex;
      if (nextIndex >= 0) activeIndex = nextIndex;
      animateSection(target, backwards, DEFAULT_SECTION_DURATION_MS);
    }
  });

  for (const el of stages) {
    observer.observe(el, { attributes: true, attributeFilter: ['hidden'], attributeOldValue: true });
  }

  return () => {
    observer.disconnect();
    for (const el of stages) stopElementEffect(el);
  };
}

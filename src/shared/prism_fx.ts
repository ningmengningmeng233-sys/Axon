const CARD_SELECTOR = '.home-card, .dash-panel-card, .dash-card, .session-card';

export function installPrismPointerFx(doc: Document = document): () => void {
  const root = doc.documentElement;
  let frame = 0;
  let pointerX = 0;
  let pointerY = 0;
  let activeCard: HTMLElement | null = null;

  const isOptical = (): boolean => root.dataset.surfaceStyle === 'optical';

  const clearCard = (): void => {
    if (!activeCard) return;
    activeCard.style.removeProperty('--card-mx');
    activeCard.style.removeProperty('--card-my');
    activeCard = null;
  };

  const paint = (): void => {
    frame = 0;
    if (!isOptical()) return;
    root.style.setProperty('--prism-mx', `${pointerX}px`);
    root.style.setProperty('--prism-my', `${pointerY}px`);
    if (activeCard) {
      const box = activeCard.getBoundingClientRect();
      activeCard.style.setProperty('--card-mx', `${pointerX - box.left}px`);
      activeCard.style.setProperty('--card-my', `${pointerY - box.top}px`);
    }
  };

  const schedule = (): void => {
    if (!frame) frame = window.requestAnimationFrame(paint);
  };

  const onMove = (ev: PointerEvent): void => {
    if (!isOptical()) return;
    pointerX = ev.clientX;
    pointerY = ev.clientY;
    const card = ev.target instanceof Element ? ev.target.closest<HTMLElement>(CARD_SELECTOR) : null;
    if (card !== activeCard) {
      clearCard();
      activeCard = card;
    }
    root.dataset.prismHover = '1';
    schedule();
  };

  const reset = (): void => {
    if (frame) {
      window.cancelAnimationFrame(frame);
      frame = 0;
    }
    clearCard();
    delete root.dataset.prismHover;
    root.style.removeProperty('--prism-mx');
    root.style.removeProperty('--prism-my');
  };

  const onVisibility = (): void => {
    if (doc.visibilityState === 'hidden') reset();
  };

  doc.addEventListener('pointermove', onMove, { passive: true });
  doc.addEventListener('pointerleave', reset);
  window.addEventListener('blur', reset);
  doc.addEventListener('visibilitychange', onVisibility);

  return () => {
    doc.removeEventListener('pointermove', onMove);
    doc.removeEventListener('pointerleave', reset);
    window.removeEventListener('blur', reset);
    doc.removeEventListener('visibilitychange', onVisibility);
    reset();
  };
}

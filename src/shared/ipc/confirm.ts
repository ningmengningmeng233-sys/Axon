export function askConfirm(msg: string, okLabel = '确定', title?: string): Promise<boolean> {
  if (typeof document === 'undefined') return Promise.resolve(true);
  return new Promise((resolve) => {
    let settled = false;
    const isDanger = /删除|撤回|重置|停用|移除|清除|清空|还原|断开/.test(okLabel);
    const mk = <K extends keyof HTMLElementTagNameMap>(t: K, cls: string) => {
      const n = document.createElement(t);
      n.className = cls;
      return n;
    };
    const ov = mk('div', 'lg-confirm-ov');
    ov.style.cssText = 'z-index: 120';
    const box = mk('div', 'lg-confirm-box');
    box.setAttribute('role', 'dialog');
    box.setAttribute('aria-modal', 'true');
    const head = mk('div', 'lg-confirm-head');
    const ttl = mk('div', 'lg-confirm-title');
    ttl.textContent = title?.trim() || (isDanger ? '安全确认' : '确认操作');
    head.appendChild(ttl);
    const p = mk('div', 'lg-confirm-msg');
    p.textContent = msg;
    const row = mk('div', 'lg-confirm-actions');
    const done = (v: boolean) => {
      if (settled) return;
      settled = true;
      document.removeEventListener('keydown', onKey);
      ov.remove();
      resolve(v);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') done(false);
    };
    const mkBtn = (txt: string, cls: string, v: boolean) => {
      const b = mk('button', `lg-confirm-btn ${cls}`);
      b.type = 'button';
      b.textContent = txt;
      b.onclick = () => done(v);
      return b;
    };
    const btnNo = mkBtn('取消', 'is-cancel', false);
    const btnOk = mkBtn(okLabel, isDanger ? 'is-danger' : 'is-ok', true);
    ov.onclick = (e) => {
      if (e.target === ov) done(false);
    };
    document.addEventListener('keydown', onKey);
    row.append(btnNo, btnOk);
    box.append(head, p, row);
    ov.appendChild(box);
    document.body.appendChild(ov);
    btnNo.focus();
  });
}

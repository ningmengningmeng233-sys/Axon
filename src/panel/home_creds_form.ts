import { ipc, type LimitProviderStatus } from '../shared/ipc.ts';
import { byId, domBtn, domEl as mk, evOn } from '../shared/format.ts';
import { createBrandIconElement } from '../shared/brand_icons.ts';
import { LIMIT_PROVIDER_CATALOG } from './logic.ts';
import { failMsg, quotaStore, toast } from './ctx.ts';

interface LimitCredRowNodes {
  box: HTMLElement;
  statusTag: HTMLElement;
  form: HTMLElement | null;
  secretInput: HTMLInputElement | null;
  baseUrlInput: HTMLInputElement | null;
}

export interface HomeCredsFormDeps {
  renderLimitsCard: () => void;
  renderCustomPlansHost: (credsWrap: HTMLElement) => void;
}

export interface HomeCredsFormController {
  renderLimitCredsList: () => void;
  dispose: () => void;
}

const getCredSourceLabel = (live: LimitProviderStatus | undefined): string =>
  live?.credential_source === 'local_auto'
    ? '本地探测'
    : live?.credential_source === 'imported'
      ? '已导入'
      : live?.credential_source === 'manual'
        ? '已配置'
        : '未配置';

export function createHomeCredsForm(deps: HomeCredsFormDeps): HomeCredsFormController {
  let expandedCredProviderId: string | null = null;
  let credsDirty = false;
  let credsWrapRef: HTMLElement | null = null;
  let credsCatalogSig = '';
  const credsRows = new Map<string, LimitCredRowNodes>();
  let drawerObserver: MutationObserver | null = null;

  const isSettingsDrawerHidden = (): boolean => {
    const drawer = byId('settings-drawer');
    return Boolean(drawer && drawer.hidden);
  };

  const closeCredForm = (nodes: LimitCredRowNodes) => {
    if (nodes.secretInput) nodes.secretInput.value = '';
    if (nodes.baseUrlInput) nodes.baseUrlInput.value = '';
    if (nodes.form) {
      nodes.form.remove();
      nodes.form = null;
    }
    nodes.secretInput = null;
    nodes.baseUrlInput = null;
  };

  const openCredForm = (item: (typeof LIMIT_PROVIDER_CATALOG)[number], nodes: LimitCredRowNodes) => {
    if (nodes.form) return;
    const form = mk('div', 'limit-cred-form');
    const secretInput = mk('input');
    secretInput.type = 'password';
    secretInput.placeholder = item.placeholder;
    const baseUrlStorageKey = `axon.v2.limitBaseUrl.${item.id}`;
    let baseUrlInput: HTMLInputElement | null = null;
    if (item.needsBaseUrl) {
      baseUrlInput = mk('input');
      baseUrlInput.type = 'text';
      baseUrlInput.placeholder = '接口网址（如 https://api.example.com）';
      try { baseUrlInput.value = localStorage.getItem(baseUrlStorageKey) ?? ''; } catch {}
      form.append(baseUrlInput);
    }
    form.append(secretInput);

    const updateCred = (secret: string, baseUrl: string | null, okMsg: string, errMsg: string) =>
      void ipc.setLimitCredential(item.id, secret, baseUrl).then((limits) => {
        if (nodes.secretInput) nodes.secretInput.value = '';
        quotaStore.setSnap({ ...quotaStore.getSnap(), limits });
        deps.renderLimitsCard();
        renderLimitCredsList();
        toast(okMsg);
      }).catch(failMsg(errMsg));

    const row = mk('div', 'row-actions');
    row.append(
      domBtn('btn-pri', '加密保存', () => {
        const secret = secretInput.value.trim();
        if (!secret) { toast('请先输入凭据密钥；如需删除请点击「清除」'); secretInput.focus(); return; }
        const baseUrl = baseUrlInput?.value.trim() || null;
        try { if (baseUrl) localStorage.setItem(baseUrlStorageKey, baseUrl); else localStorage.removeItem(baseUrlStorageKey); } catch {}
        updateCred(secret, baseUrl, `${item.label} 凭据已加密保存并刷新`, '保存凭据失败');
      }),
      domBtn('micro-btn', '清除', () => {
        try { localStorage.removeItem(baseUrlStorageKey); } catch {}
        updateCred('', null, `已清除 ${item.label} 手动凭据`, '清除凭据失败');
      }),
      domBtn('micro-btn', '取消', () => {
        expandedCredProviderId = null;
        closeCredForm(nodes);
      }),
    );
    form.append(row);
    nodes.form = form;
    nodes.secretInput = secretInput;
    nodes.baseUrlInput = baseUrlInput;
    nodes.box.append(form);
  };

  const syncCredExpandedForms = () => {
    for (const item of LIMIT_PROVIDER_CATALOG) {
      const nodes = credsRows.get(item.id);
      if (!nodes) continue;
      if (expandedCredProviderId === item.id) {
        if (!nodes.form) openCredForm(item, nodes);
      } else if (nodes.form) {
        closeCredForm(nodes);
      }
    }
  };

  const renderLimitCredsList = () => {
    const wrap = byId('limit-creds-list');
    if (!wrap) return;
    if (isSettingsDrawerHidden()) {
      credsDirty = true;
      return;
    }
    credsDirty = false;

    const statusById = new Map(quotaStore.getSnap().limits.map((l) => [l.id, l]));
    const nextSig = LIMIT_PROVIDER_CATALOG.map((item) => item.id).join('|');
    const needsBuild =
      credsWrapRef !== wrap ||
      credsCatalogSig !== nextSig ||
      credsRows.size !== LIMIT_PROVIDER_CATALOG.length ||
      wrap.children.length !== LIMIT_PROVIDER_CATALOG.length ||
      LIMIT_PROVIDER_CATALOG.some((item) => credsRows.get(item.id)?.box.parentNode !== wrap);

    if (needsBuild) {
      for (const old of credsRows.values()) closeCredForm(old);
      credsRows.clear();
      wrap.replaceChildren();
      credsWrapRef = wrap;
      credsCatalogSig = nextSig;

      for (const item of LIMIT_PROVIDER_CATALOG) {
        const live = statusById.get(item.id);
        const box = mk('div', 'limit-cred-item');
        box.dataset.credProviderId = item.id;

        const head = mk('div', 'limit-cred-head');
        const left = mk('div', 'bd-name');
        left.append(createBrandIconElement(item.id, { label: item.label, size: 18 }), mk('span', 'small bold', item.label));

        const statusTag = mk('span', 'limit-status-tag', `${getCredSourceLabel(live)} ▾`);
        head.append(left, statusTag);
        const nodes: LimitCredRowNodes = { box, statusTag, form: null, secretInput: null, baseUrlInput: null };
        evOn(head, 'click', () => {
          expandedCredProviderId = expandedCredProviderId === item.id ? null : item.id;
          syncCredExpandedForms();
        });
        box.append(head);
        credsRows.set(item.id, nodes);
        wrap.append(box);
      }
      syncCredExpandedForms();
    } else {
      for (const item of LIMIT_PROVIDER_CATALOG) {
        const nodes = credsRows.get(item.id);
        if (!nodes) continue;
        const nextText = `${getCredSourceLabel(statusById.get(item.id))} ▾`;
        if (nodes.statusTag.textContent !== nextText) nodes.statusTag.textContent = nextText;
      }
      syncCredExpandedForms();
    }
    deps.renderCustomPlansHost(wrap);
  };

  const settingsDrawer = byId('settings-drawer');
  if (settingsDrawer && typeof MutationObserver !== 'undefined') {
    drawerObserver = new MutationObserver(() => {
      if (!settingsDrawer.hidden && credsDirty) renderLimitCredsList();
    });
    drawerObserver.observe(settingsDrawer, { attributes: true, attributeFilter: ['hidden'] });
  }

  const dispose = () => {
    drawerObserver?.disconnect();
    drawerObserver = null;
  };

  return { renderLimitCredsList, dispose };
}

import {
  formatIpcError,
  ipc,
  isTauriRuntime,
  type HubServiceProfile,
  type HubServiceStatus,
  type HubSnapshot,
} from '../shared/ipc.ts';

export type HubTabId = 'wizard' | 'services' | 'qr';

export interface HubWizardController {
  open: (tab?: HubTabId, qrTargetId?: string) => void;
  close: () => void;
  refresh: (silent?: boolean) => Promise<void>;
  isOpen: () => boolean;
}

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls = '',
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}

export function initHubWizard(opts: {
  showToast: (msg: string) => void;
  onRefreshMainState: () => Promise<void>;
}): HubWizardController {
  const modal = document.getElementById('hub-wizard-modal');
  const body = document.getElementById('hub-wizard-body');
  const onboardingStrip = document.getElementById('onboarding-strip');
  const onboardingStepsEl = document.getElementById('onboarding-steps');

  let activeTab: HubTabId = 'wizard';
  let activeQrServiceId = 'muse-mcp';
  let latestSnap: HubSnapshot | null = null;
  let cmdcLogText = '';
  let probeMessage = '';
  let busyKey = '';

  const setActiveTabUi = (tab: HubTabId) => {
    activeTab = tab;
    document.querySelectorAll<HTMLButtonElement>('#hub-tabs .hub-tab-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.hubTab === tab);
    });
  };

  const renderOnboardingStrip = (snap: HubSnapshot) => {
    if (!onboardingStrip || !onboardingStepsEl) return;
    const allDone = snap.onboarding_steps.every(Boolean);
    onboardingStrip.hidden = snap.onboarding_dismissed || allDone;
    if (onboardingStrip.hidden) return;
    const labels: ReadonlyArray<readonly [string, HubTabId]> = [
      ['① 装好通道', 'wizard'],
      ['② 连云电脑/手机', 'wizard'],
      ['③ 接好本机工具', 'services'],
    ];
    onboardingStepsEl.replaceChildren();
    labels.forEach(([txt, tab], idx) => {
      const done = Boolean(snap.onboarding_steps[idx]);
      const chip = el('button', `ob-step-chip${done ? ' is-done' : ''}`, done ? `✓ ${txt.slice(2)}` : txt);
      chip.type = 'button';
      chip.addEventListener('click', () => open(tab));
      onboardingStepsEl.appendChild(chip);
    });
  };

  const runAction = async (key: string, fn: () => Promise<void>) => {
    if (busyKey) return;
    busyKey = key;
    renderBody();
    try {
      await fn();
    } catch (e) {
      opts.showToast(formatIpcError(e));
    } finally {
      busyKey = '';
      await refresh(true);
    }
  };

  const renderWizardTab = (snap: HubSnapshot, root: HTMLElement) => {
    const ts = snap.tailscale;
    const tsOk = ts.installed && ts.logged_in;

    // Step 1: Channel Doctor
    const c1 = el('section', 'hub-card');
    const h1 = el('div', 'hub-card-head');
    h1.append(
      el('span', 'hub-card-title', '① 最稳通道：Tailscale（按需安装，绝不撑大安装包）'),
      el('span', `hub-badge ${tsOk ? 'is-ok' : snap.cloudflared_installed ? 'is-warn' : ''}`, tsOk ? 'Tailscale 已就绪' : snap.cloudflared_installed ? '备用线可用' : '待配置'),
    );
    c1.appendChild(h1);

    const pills = el('div', 'hub-check-row');
    const mkPill = (lb: string, ok: boolean) => el('span', `hub-chk ${ok ? 'is-ok' : ''}`, `${ok ? '●' : '○'} ${lb}`);
    pills.append(
      mkPill('已安装', ts.installed),
      mkPill('后台运行', ts.service_running),
      mkPill('已登录', ts.logged_in),
      mkPill('公网 Funnel', ts.funnel_ready),
    );
    c1.appendChild(pills);
    c1.appendChild(el('p', 'hub-hint', ts.hint));

    const a1 = el('div', 'hub-btn-row');
    if (!ts.installed) {
      const bWin = el('button', 'ctrl-btn ctrl-accent', busyKey === 'ts-win' ? '打开中…' : '一键安装 Tailscale');
      bWin.type = 'button';
      bWin.addEventListener('click', () => void runAction('ts-win', async () => {
        const r = await ipc.hubHelperAction('tailscale_winget');
        opts.showToast(r.message);
      }));
      const bDl = el('button', 'ctrl-btn', '去官网下载');
      bDl.type = 'button';
      bDl.addEventListener('click', () => void runAction('ts-dl', async () => {
        const r = await ipc.hubHelperAction('tailscale_open_download');
        opts.showToast(r.message);
      }));
      a1.append(bWin, bDl);
    } else if (!ts.service_running || !ts.logged_in) {
      const bGui = el('button', 'ctrl-btn ctrl-accent', '拉起 Tailscale 登录');
      bGui.type = 'button';
      bGui.addEventListener('click', () => void runAction('ts-gui', async () => {
        const r = await ipc.hubHelperAction('tailscale_launch_gui');
        opts.showToast(r.message);
      }));
      a1.appendChild(bGui);
    } else {
      const bDns = el('button', 'micro-btn', '开 MagicDNS');
      bDns.type = 'button';
      bDns.addEventListener('click', () => void ipc.hubHelperAction('tailscale_admin_dns').then((r) => opts.showToast(r.message)));
      const bAcl = el('button', 'micro-btn', '开 Funnel 权限');
      bAcl.type = 'button';
      bAcl.addEventListener('click', () => void ipc.hubHelperAction('tailscale_admin_acls').then((r) => opts.showToast(r.message)));
      a1.append(bDns, bAcl);
    }
    const bCf = el('button', 'micro-btn', snap.cloudflared_installed ? '备用线(CF)已备好' : busyKey === 'cf-dl' ? '下载中…' : '下免登录备用线(CF)');
    bCf.type = 'button';
    bCf.disabled = snap.cloudflared_installed || Boolean(busyKey);
    bCf.addEventListener('click', () => void runAction('cf-dl', async () => {
      const r = await ipc.hubHelperAction('cloudflared_download');
      opts.showToast(r.message);
    }));
    a1.appendChild(bCf);
    c1.appendChild(a1);
    root.appendChild(c1);

    // Step 2: Connect Muse / Cloud PC
    const c2 = el('section', 'hub-card');
    const mcpUrl = snap.active_mcp_endpoint;
    const h2 = el('div', 'hub-card-head');
    h2.append(
      el('span', 'hub-card-title', '② 一键连 Muse / 云电脑'),
      el('span', `hub-badge ${mcpUrl ? 'is-ok' : ''}`, mcpUrl ? '桥接在线' : '未启动'),
    );
    c2.appendChild(h2);
    c2.appendChild(
      el(
        'p',
        'hub-hint',
        mcpUrl
          ? '桥接已就绪：复制下方专属地址粘进 Muse / 云电脑的远程 MCP 栏即可操控本机；点「测通」验证延迟。'
          : '点「一键启动桥接」会自动优先选 Tailscale（未登录时用备用通道）并生成专属连接地址。',
      ),
    );
    if (mcpUrl) {
      const urlBox = el('div', 'hub-url-box', mcpUrl);
      urlBox.title = mcpUrl;
      c2.appendChild(urlBox);
    }
    const a2 = el('div', 'hub-btn-row');
    const bStart = el('button', 'ctrl-btn ctrl-accent', busyKey === 'mcp-start' ? '启动中…' : mcpUrl ? '重启桥接' : '一键启动桥接');
    bStart.type = 'button';
    bStart.addEventListener('click', () => void runAction('mcp-start', async () => {
      const r = await ipc.hubServiceAction('muse-mcp', 'start_local');
      opts.showToast(r.message);
      await opts.onRefreshMainState();
    }));
    a2.appendChild(bStart);
    if (mcpUrl) {
      const bCopy = el('button', 'ctrl-btn', '复制地址');
      bCopy.type = 'button';
      bCopy.addEventListener('click', () => void ipc.copyTextClipboard(mcpUrl).then((ok) => opts.showToast(ok ? '已复制 Muse 桥接地址' : '复制失败')));
      const bProbe = el('button', 'micro-btn', busyKey === 'probe' ? '测速中…' : '测通');
      bProbe.type = 'button';
      bProbe.addEventListener('click', () => void runAction('probe', async () => {
        const res = await ipc.hubProbeUrl(mcpUrl);
        probeMessage = res.diagnosis;
        opts.showToast(res.diagnosis);
      }));
      const bQr = el('button', 'micro-btn', '扫码');
      bQr.type = 'button';
      bQr.addEventListener('click', () => open('qr', 'muse-mcp'));
      a2.append(bCopy, bProbe, bQr);
    }
    c2.appendChild(a2);
    if (probeMessage) {
      c2.appendChild(el('div', 'hub-probe-out', probeMessage));
    }
    root.appendChild(c2);

    // Step 3: Phone ADB Link
    const c3 = el('section', 'hub-card');
    const ph = snap.phone;
    const onlinePhones = ph.devices.filter((d) => d.state === 'device');
    const h3 = el('div', 'hub-card-head');
    h3.append(
      el('span', 'hub-card-title', '③ 接通手机（给云电脑操控）'),
      el('span', `hub-badge ${onlinePhones.length > 0 ? 'is-ok' : ph.adb_installed ? 'is-warn' : ''}`, onlinePhones.length > 0 ? `${onlinePhones.length} 台在线` : ph.adb_installed ? '待连手机' : '缺 ADB'),
    );
    c3.appendChild(h3);
    c3.appendChild(el('p', 'hub-hint', ph.hint));

    if (ph.devices.length > 0) {
      const devList = el('div', 'hub-dev-list');
      for (const d of ph.devices) {
        const ok = d.state === 'device';
        devList.appendChild(
          el('div', `hub-dev-chip ${ok ? 'is-ok' : 'is-warn'}`, `${ok ? '📱' : '⚠️'} ${d.model} (${d.state === 'device' ? '已就绪' : d.state === 'unauthorized' ? '请在手机点允许调试' : d.state})`),
        );
      }
      c3.appendChild(devList);
    }

    const a3 = el('div', 'hub-btn-row');
    if (!ph.adb_installed) {
      const bAdb = el('button', 'ctrl-btn ctrl-accent', busyKey === 'adb-dl' ? '下载解压中…' : '按需下载官方 ADB');
      bAdb.type = 'button';
      bAdb.addEventListener('click', () => void runAction('adb-dl', async () => {
        const r = await ipc.hubHelperAction('adb_download');
        opts.showToast(r.message);
      }));
      const bWeb = el('button', 'micro-btn', '官方页');
      bWeb.type = 'button';
      bWeb.addEventListener('click', () => void ipc.hubHelperAction('adb_open_download').then((r) => opts.showToast(r.message)));
      a3.append(bAdb, bWeb);
    } else {
      const addrInput = el('input', 'hub-mini-input');
      addrInput.type = 'text';
      addrInput.placeholder = '无线调试 IP:端口（如 192.168.1.8:5555）';
      const bConn = el('button', 'ctrl-btn ctrl-accent', busyKey === 'adb-conn' ? '连接中…' : '无线连手机');
      bConn.type = 'button';
      bConn.addEventListener('click', () => {
        const addr = addrInput.value.trim();
        if (!addr) {
          opts.showToast('请先输入手机无线调试页面显示的 IP:端口');
          return;
        }
        void runAction('adb-conn', async () => {
          const r = await ipc.hubAdbConnect(addr, null);
          opts.showToast(r.message);
        });
      });
      const bScr = el('button', 'micro-btn', '装投屏');
      bScr.type = 'button';
      bScr.title = '打开开源免费投屏工具 scrcpy 官方页';
      bScr.addEventListener('click', () => void ipc.hubHelperAction('scrcpy_open_download').then((r) => opts.showToast(r.message)));
      a3.append(addrInput, bConn, bScr);
    }
    c3.appendChild(a3);
    c3.appendChild(el('p', 'hub-tip', '小白提示：手机打开「设置 → 关于手机 → 连点 7 次版本号」解锁开发者选项，再开「USB 调试」或「无线调试」即可。'));
    root.appendChild(c3);
  };

  const renderServicesTab = (snap: HubSnapshot, root: HTMLElement) => {
    const intro = el(
      'p',
      'hub-hint',
      '绿灯=本机在跑，蓝灯=已通过 Tailscale 暴露。建议给自己手机访问的网关选「内网(仅自己)」，不限数量且外人扫不到；公网 Funnel 最多同时开 3 个端口。',
    );
    root.appendChild(intro);

    for (const svc of snap.services) {
      const prof = svc.profile;
      const card = el('section', 'hub-card');
      const head = el('div', 'hub-card-head');
      const urlHint = (svc.tailscale_url ?? '').toLowerCase();
      const exposedLabel = svc.tailscale_mode === 'serve'
        ? 'Tailscale 内网'
        : urlHint.includes('.ts.net')
          ? 'Tailscale 公网'
          : urlHint.includes('ngrok')
            ? 'ngrok 公网'
            : urlHint.includes('trycloudflare.com')
              ? 'CF 公网'
              : '公网在线';
      const stateCls = svc.tailscale_exposed ? 'is-exposed' : svc.local_online ? 'is-ok' : '';
      const stateTxt = svc.tailscale_exposed
        ? exposedLabel
        : svc.local_online
          ? (prof.kind === 'cli_tool' ? 'CLI 已就绪' : `本机 :${svc.effective_port}`)
          : '未启动';
      head.append(
        el('span', 'hub-card-title', prof.name),
        el('span', `hub-badge ${stateCls}`, stateTxt),
      );
      card.appendChild(head);
      if (prof.description) card.appendChild(el('p', 'hub-hint', prof.description));
      if (svc.tailscale_url) {
        card.appendChild(el('div', 'hub-url-box', svc.tailscale_url));
      }

      const row = el('div', 'hub-btn-row');
      if (prof.kind === 'cli_tool') {
        const bSt = el('button', 'ctrl-btn ctrl-accent', busyKey === 'cmdc-st' ? '查询中…' : '查账号池余量');
        bSt.type = 'button';
        bSt.addEventListener('click', () => void runAction('cmdc-st', async () => {
          const r = await ipc.hubServiceAction(prof.id, 'cmdc_status');
          cmdcLogText = r.detail || r.message;
          opts.showToast(r.message);
        }));
        const bRs = el('button', 'ctrl-btn', '重置冷却');
        bRs.type = 'button';
        bRs.addEventListener('click', () => void runAction('cmdc-rs', async () => {
          const r = await ipc.hubServiceAction(prof.id, 'cmdc_reset');
          cmdcLogText = r.detail || r.message;
          opts.showToast(r.message);
        }));
        const bTm = el('button', 'micro-btn', '开终端');
        bTm.type = 'button';
        bTm.addEventListener('click', () => void runAction('cmdc-tm', async () => {
          const r = await ipc.hubServiceAction(prof.id, 'cmdc_terminal');
          opts.showToast(r.message);
        }));
        row.append(bSt, bRs, bTm);
      } else {
        if (!svc.local_online) {
          const bRun = el('button', 'ctrl-btn ctrl-accent', busyKey === `run-${prof.id}` ? '启动中…' : '一键启动');
          bRun.type = 'button';
          bRun.addEventListener('click', () => void runAction(`run-${prof.id}`, async () => {
            const r = await ipc.hubServiceAction(prof.id, 'start_local');
            opts.showToast(r.message);
            await opts.onRefreshMainState();
          }));
          row.appendChild(bRun);
        }
        if (prof.kind === 'local_http') {
          const bPick = el('button', 'micro-btn', svc.detected_path ? '改路径' : '指定程序');
          bPick.type = 'button';
          bPick.addEventListener('click', () => void runAction(`pick-${prof.id}`, async () => {
            const picked = await ipc.pickShortcutTarget('app');
            if (!picked?.path) return;
            const updated: HubServiceProfile[] = snap.services.map((s) =>
              s.profile.id === prof.id ? { ...s.profile, launch_path: picked.path } : s.profile,
            );
            await ipc.saveHubServices(updated);
            opts.showToast(`已绑定「${prof.name}」程序路径`);
          }));
          row.appendChild(bPick);
        }
        if (svc.tailscale_exposed) {
          const bOff = el('button', 'micro-btn', '停暴露');
          bOff.type = 'button';
          bOff.addEventListener('click', () => void runAction(`off-${prof.id}`, async () => {
            const r = await ipc.hubServiceAction(prof.id, 'unexpose');
            opts.showToast(r.message);
          }));
          row.appendChild(bOff);
        } else {
          const bServe = el('button', 'micro-btn', '内网连(仅自己)');
          bServe.type = 'button';
          bServe.addEventListener('click', () => void runAction(`sv-${prof.id}`, async () => {
            const r = await ipc.hubServiceAction(prof.id, 'expose_serve');
            opts.showToast(r.message);
          }));
          const bFunnel = el('button', 'micro-btn', '公网连');
          bFunnel.type = 'button';
          bFunnel.addEventListener('click', () => void runAction(`fn-${prof.id}`, async () => {
            const r = await ipc.hubServiceAction(prof.id, 'expose_funnel');
            opts.showToast(r.message);
          }));
          row.append(bServe, bFunnel);
        }
        const shareUrl = svc.tailscale_url || svc.local_url;
        if (shareUrl) {
          const bCopy = el('button', 'micro-btn', '复制');
          bCopy.type = 'button';
          bCopy.addEventListener('click', () => void ipc.copyTextClipboard(shareUrl).then((ok) => opts.showToast(ok ? `已复制 ${prof.name} 地址` : '复制失败')));
          const bQr = el('button', 'micro-btn', '扫码');
          bQr.type = 'button';
          bQr.addEventListener('click', () => open('qr', prof.id));
          row.append(bCopy, bQr);
        }
        if (!['muse-mcp', 'cmdc-pak', 'hark-gateway', 'cmdc-pool'].includes(prof.id)) {
          const bDel = el('button', 'micro-btn', '删');
          bDel.type = 'button';
          bDel.addEventListener('click', () => void runAction(`del-${prof.id}`, async () => {
            const next = snap.services.map((s) => s.profile).filter((p) => p.id !== prof.id);
            await ipc.saveHubServices(next);
            opts.showToast(`已移除 ${prof.name}`);
          }));
          row.appendChild(bDel);
        }
      }
      card.appendChild(row);

      if (prof.kind === 'cli_tool' && cmdcLogText) {
        card.appendChild(el('pre', 'hub-pre', cmdcLogText));
      }
      root.appendChild(card);
    }

    // Add custom local service form
    const addCard = el('section', 'hub-card');
    addCard.appendChild(el('span', 'hub-card-title', '+ 添加其他本地软件或网关'));
    const form = el('div', 'hub-add-grid');
    const nameIn = el('input', 'hub-mini-input');
    nameIn.type = 'text';
    nameIn.placeholder = '名称（如 Ollama / 酒馆）';
    const portIn = el('input', 'hub-mini-input');
    portIn.type = 'number';
    portIn.placeholder = '端口（如 11434）';
    const bAdd = el('button', 'ctrl-btn ctrl-accent', '添加');
    bAdd.type = 'button';
    bAdd.addEventListener('click', () => {
      const nm = nameIn.value.trim();
      const pt = Number.parseInt(portIn.value.trim(), 10);
      if (!nm || !Number.isFinite(pt) || pt < 1 || pt > 65535) {
        opts.showToast('请输入名称和 1~65535 的本地端口号');
        return;
      }
      void runAction('add-svc', async () => {
        const next: HubServiceProfile[] = [
          ...snap.services.map((s) => s.profile),
          {
            id: `custom-${Date.now()}`,
            name: nm,
            kind: 'local_http',
            port: pt,
            launch_path: null,
            launch_args: [],
            exposure: 'serve',
            tailscale_port: pt,
            description: `自定义本地端口 127.0.0.1:${pt}`,
            guide_url: null,
            pinned_in_menu: false,
          },
        ];
        await ipc.saveHubServices(next);
        opts.showToast(`已添加「${nm}」(:${pt})`);
      });
    });
    form.append(nameIn, portIn, bAdd);
    addCard.appendChild(form);
    root.appendChild(addCard);
  };

  const renderQrTab = (snap: HubSnapshot, root: HTMLElement) => {
    const list: HubServiceStatus[] = snap.services.filter((s) => s.profile.kind !== 'cli_tool');
    if (!list.some((s) => s.profile.id === activeQrServiceId) && list.length > 0) {
      activeQrServiceId = list[0].profile.id;
    }
    const chipRow = el('div', 'hub-qr-chips');
    for (const s of list) {
      const c = el('button', `hub-qr-chip${s.profile.id === activeQrServiceId ? ' active' : ''}`, s.profile.name);
      c.type = 'button';
      c.addEventListener('click', () => {
        activeQrServiceId = s.profile.id;
        renderBody();
      });
      chipRow.appendChild(c);
    }
    root.appendChild(chipRow);

    const cur = list.find((s) => s.profile.id === activeQrServiceId);
    const url = cur?.tailscale_url
      || (cur?.profile.kind === 'builtin_mcp' ? snap.active_mcp_endpoint : null)
      || null;

    const card = el('section', 'hub-card hub-qr-card');
    if (!url) {
      card.appendChild(el('p', 'hub-hint', `${cur?.profile.name ?? '该服务'} 还没有开启 Tailscale 或远程通道，所以手机还扫不了。`));
      const bGo = el('button', 'ctrl-btn ctrl-accent', '去一键开启通道');
      bGo.type = 'button';
      bGo.addEventListener('click', () => open(cur?.profile.kind === 'builtin_mcp' ? 'wizard' : 'services'));
      card.appendChild(bGo);
      root.appendChild(card);
      return;
    }

    const box = el('div', 'hub-qr-stage', '生成离线二维码中…');
    card.appendChild(box);
    card.appendChild(
      el(
        'span',
        `hub-badge ${cur?.tailscale_mode === 'serve' ? 'is-ok' : 'is-warn'}`,
        cur?.tailscale_mode === 'serve'
          ? '🔒 仅限登录你同一 Tailscale 的手机可扫'
          : '🌐 公网可扫（含地址/密钥，切勿发给陌生人）',
      ),
    );
    card.appendChild(el('div', 'hub-url-box', url));
    const acts = el('div', 'hub-btn-row');
    const bCopy = el('button', 'ctrl-btn ctrl-accent', '复制完整链接');
    bCopy.type = 'button';
    bCopy.addEventListener('click', () => void ipc.copyTextClipboard(url).then((ok) => opts.showToast(ok ? '已复制链接' : '复制失败')));
    const bProbe = el('button', 'ctrl-btn', '测通');
    bProbe.type = 'button';
    bProbe.addEventListener('click', () => void runAction('qr-probe', async () => {
      const r = await ipc.hubProbeUrl(url);
      opts.showToast(r.diagnosis);
    }));
    acts.append(bCopy, bProbe);
    card.appendChild(acts);
    root.appendChild(card);

    void ipc.generateQrSvg(url).then((svg) => {
      box.innerHTML = svg;
    }).catch(() => {
      box.textContent = '二维码生成失败';
    });
  };

  const renderBody = () => {
    if (!body) return;
    body.replaceChildren();
    if (!latestSnap) {
      body.appendChild(el('p', 'hub-hint', '正在实时体检 Tailscale、手机 ADB 与本机网关…'));
      return;
    }
    if (activeTab === 'wizard') renderWizardTab(latestSnap, body);
    else if (activeTab === 'services') renderServicesTab(latestSnap, body);
    else renderQrTab(latestSnap, body);
  };

  const refresh = async (silent = false) => {
    if (!isTauriRuntime()) return;
    try {
      latestSnap = await ipc.getHubSnapshot();
      renderOnboardingStrip(latestSnap);
      if (modal && !modal.hidden) renderBody();
    } catch (e) {
      if (!silent) opts.showToast(`体检失败：${formatIpcError(e)}`);
    }
  };

  const open = (tab: HubTabId = 'wizard', qrTargetId?: string) => {
    if (qrTargetId) activeQrServiceId = qrTargetId;
    setActiveTabUi(tab);
    if (modal) modal.hidden = false;
    renderBody();
    void refresh(false);
  };

  const close = () => {
    if (modal) modal.hidden = true;
  };

  document.querySelectorAll<HTMLButtonElement>('#hub-tabs .hub-tab-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      const t = (btn.dataset.hubTab as HubTabId) || 'wizard';
      setActiveTabUi(t);
      renderBody();
    });
  });
  document.getElementById('btn-hub-refresh')?.addEventListener('click', () => {
    void refresh(false).then(() => opts.showToast('已完成环境与网关体检'));
  });
  document.getElementById('btn-close-hub-wizard')?.addEventListener('click', close);
  document.getElementById('btn-dismiss-onboarding')?.addEventListener('click', () => {
    if (onboardingStrip) onboardingStrip.hidden = true;
    void ipc.setOnboardingDismissed(true).catch(() => {});
  });
  document.getElementById('btn-open-hub-wizard')?.addEventListener('click', () => open('wizard'));
  document.getElementById('btn-open-hub-qr')?.addEventListener('click', () => open('qr'));

  // Initial background check so onboarding strip renders accurately on startup
  window.setTimeout(() => void refresh(true), 350);

  return {
    open,
    close,
    refresh,
    isOpen: () => Boolean(modal && !modal.hidden),
  };
}

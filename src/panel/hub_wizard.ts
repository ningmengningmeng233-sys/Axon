import {
  extractErrorParts,
  formatIpcError,
  ipc,
  isTauriRuntime,
  type HubOneClickConnectResult,
  type HubServiceProfile,
  type HubSnapshot,
  type RemoteConfigState,
  type TunnelState,
} from '../shared/ipc.ts';

export type HubViewId = 'home' | 'cloud' | 'phone' | 'apps';
export type HubTabId = HubViewId | 'wizard' | 'services' | 'qr';

export interface HubWizardController {
  open: (view?: HubTabId, autoServiceId?: string) => void;
  close: () => void;
  refresh: (silent?: boolean, force?: boolean) => Promise<boolean>;
  onTunnelState: (st: TunnelState) => void;
  onRemoteConfigUpdated: () => void;
  onUnauthorized: () => void;
  isOpen: () => boolean;
}

function isSafeDlUrl(raw?: string | null): raw is string {
  const s = (raw ?? '').trim();
  if (!s || /[\r\n\0]/.test(s)) return false;
  try {
    const u = new URL(s);
    return (u.protocol === 'https:' || (u.protocol === 'http:' && (u.hostname === '127.0.0.1' || u.hostname === 'localhost'))) && !u.username && !u.password;
  } catch {
    return false;
  }
}

const TOOL_ALIASES: Record<string, string[]> = {
  'cmdc-pak': ['cmdc-pak', 'pak'],
  'hark-gateway': ['hark-gateway', 'hark'],
  'cmdc-pool': ['cmdc-pool', 'cmdc'],
};

function resolveToolDownloadInfo(prof: HubServiceProfile, rc: RemoteConfigState | null): { url: string | null; desc: string } {
  let url = isSafeDlUrl(prof.guide_url) ? prof.guide_url : null;
  let desc = prof.description || '';
  const tools = rc?.tools;
  if (tools) {
    for (const key of TOOL_ALIASES[prof.id] ?? [prof.id]) {
      const meta = tools[key];
      if (!meta) continue;
      if (!url && isSafeDlUrl(meta.download_url)) url = meta.download_url;
      if (meta.desc && meta.desc.trim()) desc = meta.desc.trim();
      break;
    }
  }
  return { url, desc };
}

function appendTechError(parent: HTMLElement, rawErr: unknown, fallbackPrefix = ''): void {
  const parts = extractErrorParts(rawErr);
  const msg = fallbackPrefix ? `${fallbackPrefix}${parts.message}` : parts.message;
  parent.appendChild(el('div', 'hub-probe-out', msg));
  if (parts.detail) {
    const det = el('details', 'tech-details');
    det.appendChild(el('summary', undefined, '技术详情'));
    det.appendChild(el('pre', undefined, parts.detail));
    parent.appendChild(det);
  }
}

function buildMcpClientTemplate(kind: 'cursor' | 'claude' | 'cherry', url: string): string {
  if (kind === 'cursor') {
    return JSON.stringify({ mcpServers: { lingohub: { url } } }, null, 2);
  }
  if (kind === 'claude') {
    return `claude mcp add --transport http lingohub "${url}"`;
  }
  return JSON.stringify({ name: '智枢 LingoHub', type: 'streamableHttp', baseUrl: url }, null, 2);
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

function normalizeView(raw?: HubTabId): HubViewId {
  if (raw === 'cloud' || raw === 'phone' || raw === 'apps' || raw === 'home') return raw;
  if (raw === 'services' || raw === 'qr') return 'apps';
  if (raw === 'wizard') return 'home';
  return 'home';
}

export function initHubWizard(opts: {
  showToast: (msg: string) => void;
  onRefreshMainState: () => Promise<void>;
  onOpen?: () => void;
  isCloudBlocked?: () => boolean;
  getRemoteConfig?: () => RemoteConfigState | null;
}): HubWizardController {
  const modal = document.getElementById('hub-wizard-modal');
  const body = document.getElementById('hub-wizard-body');
  const titleEl = document.getElementById('hub-modal-title');
  const backBtn = document.getElementById('btn-hub-back');

  let view: HubViewId = 'home';
  let latestSnap: HubSnapshot | null = null;
  let busyKey = '';
  let probeText = '';
  let cmdcOut = '';
  let activeQrName = '';
  let activeQrRes: HubOneClickConnectResult | null = null;
  let activeGatePin: string | null = null;
  let activeGateSvcId: string | null = null;
  let recent401Alert = false;
  let refreshInFlight: Promise<boolean> | null = null;
  let tunnelSyncTimer: number | null = null;

  const syncHeader = () => {
    const map: Record<HubViewId, string> = {
      home: '你想做什么？',
      cloud: '让云电脑连上我电脑',
      phone: '把手机连上来给云电脑控',
      apps: '用手机打开电脑软件',
    };
    if (titleEl) titleEl.textContent = map[view];
    if (backBtn) backBtn.hidden = view === 'home';
  };

  const runBusy = async (key: string, fn: () => Promise<void>) => {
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

  const showDirectQr = async (name: string, url: string, isPublic: boolean, localUrl?: string | null) => {
    try {
      const qr_svg = await ipc.generateQrSvg(url);
      activeQrName = name;
      activeGatePin = null;
      activeGateSvcId = null;
      activeQrRes = {
        ok: true,
        step: 'ready',
        message: isPublic
          ? `✅ 「${name}」公网二维码已就绪，扫码或复制链接即可用。`
          : `✅ 「${name}」手机访问码已生成，用登了同一 Tailscale 的手机扫一下就能打开。`,
        url,
        local_url: localUrl ?? null,
        qr_svg,
        is_public: isPublic,
      };
      renderBody();
      window.setTimeout(() => {
        body?.querySelector('.hub-qr-card')?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      }, 40);
    } catch (e) {
      opts.showToast(`生成二维码失败：${formatIpcError(e)}`);
    }
  };

  const guardCloudConnect = (): boolean => {
    if (!opts.isCloudBlocked?.()) return false;
    opts.showToast('当前版本过旧，已暂停开启新的云电脑连接，请先在主面板顶部下载新版');
    return true;
  };

  const triggerOneClickService = async (svcId: string, svcName: string, preferPublic = false) => {
    if (svcId === 'muse-mcp' && guardCloudConnect()) return;
    await runBusy(`one-${svcId}`, async () => {
      const res = await ipc.hubOneClickConnect(svcId, preferPublic);
      activeQrName = svcName;
      activeGatePin = null;
      activeGateSvcId = null;
      activeQrRes = res;
      opts.showToast(res.message);
    });
  };

  const renderHomeView = (snap: HubSnapshot, root: HTMLElement) => {
    root.appendChild(el('p', 'hub-lead', '挑一件你现在想做的事，每一步只按亮着的大按钮就行：'));

    const tsReady = snap.tailscale.installed && snap.tailscale.logged_in;
    const bridgeOn = Boolean(snap.active_mcp_endpoint);
    const onlinePhones = snap.phone.devices.filter((d) => d.state === 'device').length;
    const runningApps = snap.services.filter((s) => s.profile.kind === 'local_http' && s.local_online);

    const mkTaskCard = (
      icon: string,
      title: string,
      desc: string,
      badgeTxt: string,
      badgeCls: string,
      target: HubViewId,
    ) => {
      const card = el('button', 'hub-task-card');
      card.type = 'button';
      const top = el('div', 'hub-task-top');
      top.append(
        el('span', 'hub-task-ico', icon),
        el('span', 'hub-task-title', title),
        el('span', `hub-badge ${badgeCls}`, badgeTxt),
      );
      const bot = el('div', 'hub-task-bot');
      bot.append(el('span', 'hub-task-desc', desc), el('span', 'hub-task-arrow', '进入 ›'));
      card.append(top, bot);
      card.addEventListener('click', () => {
        view = target;
        syncHeader();
        renderBody();
      });
      return card;
    };

    root.append(
      mkTaskCard(
        '☁️',
        '让云电脑连上我电脑',
        '推荐配合 Muse 云电脑，安全查看或修改你选好的文件夹',
        bridgeOn ? (tsReady ? '已稳连 ✓' : '已连上 · 可换更稳') : '选线路连接',
        bridgeOn ? 'is-ok' : 'is-warn',
        'cloud',
      ),
      mkTaskCard(
        '📱',
        '把手机连上来给云电脑控',
        '插数据线或连同一 Wi-Fi，连好后云电脑直接操作手机',
        onlinePhones > 0 ? `${onlinePhones} 台手机在线 ✓` : '去连手机',
        onlinePhones > 0 ? 'is-ok' : '',
        'phone',
      ),
      mkTaskCard(
        '📲',
        '用手机打开电脑里的软件',
        '一键打开电脑里的常用工具（含作者推荐工具）',
        runningApps.length > 0 ? `${runningApps.length} 个运行中` : '一键打开',
        runningApps.length > 0 ? 'is-ok' : '',
        'apps',
      ),
    );

    // Quick status summary footer
    const note = el(
      'div',
      'hub-soft-note',
      tsReady
        ? `🟢 Tailscale 稳定线路已登录在线，电脑休眠唤醒后也能自动稳连。`
        : snap.tailscale.installed
          ? `🟡 你电脑已装 Tailscale 但还没登录——点上面卡片就能一键打开它。`
          : `💡 智枢安装包小巧轻便，需要什么工具时再按需下载，不往电脑塞多余软件。`,
    );
    root.appendChild(note);
  };

  const renderCloudView = (snap: HubSnapshot, root: HTMLElement) => {
    const ts = snap.tailscale;
    const tsReady = ts.installed && ts.logged_in;
    const mcpUrl = snap.active_mcp_endpoint;
    const isTsBridge = Boolean(mcpUrl && mcpUrl.includes('.ts.net'));
    const isCfBridge = Boolean(mcpUrl && mcpUrl.includes('.trycloudflare.com'));

    root.appendChild(
      el('p', 'hub-lead', '主推配合 Muse 云电脑使用：选一条连接线路，把生成的连接地址粘进 Muse 就行。'),
    );

    if (recent401Alert && mcpUrl) {
      const warnCard = el('section', 'hub-card');
      const wHead = el('div', 'hub-card-head');
      wHead.append(el('span', 'hub-card-title', '⚠️ 云电脑还在用旧连接密码重连'), el('span', 'hub-badge is-warn', '需更新'));
      warnCard.append(wHead, el('p', 'hub-hint', '智枢的连接密码换过以后，云电脑里的旧链接会被拒绝。点下面按钮复制最新地址去粘贴覆盖：'));
      const wRow = el('div', 'hub-btn-row');
      const bFix401 = el('button', 'ctrl-btn ctrl-accent', '复制最新地址去替换');
      bFix401.type = 'button';
      bFix401.addEventListener('click', () => {
        recent401Alert = false;
        void ipc.copyTextClipboard(mcpUrl).then((ok) => opts.showToast(ok ? '✅ 已复制最新地址，去 Muse 粘贴替换即可' : '复制失败'));
        renderBody();
      });
      wRow.appendChild(bFix401);
      warnCard.appendChild(wRow);
      root.appendChild(warnCard);
    }

    // Two equal side-by-side cards: Tailscale vs No-registration line
    const dualGrid = el('div', 'hub-dual-grid');

    // Card 1: Install / Use Tailscale
    const tsCard = el('section', `hub-card hub-choice-card${isTsBridge ? ' is-active' : ''}`);
    const tsHead = el('div', 'hub-card-head');
    tsHead.append(
      el('span', 'hub-card-title', '装 Tailscale'),
      el('span', `hub-badge ${isTsBridge ? 'is-ok' : tsReady ? 'is-ok' : ''}`, isTsBridge ? '连接中' : tsReady ? '已就绪' : '推荐'),
    );
    tsCard.append(
      tsHead,
      el('p', 'hub-choice-sub', '要注册，但最稳'),
      el('p', 'hub-hint', '连上后几乎不掉线，电脑休眠唤醒也能自动恢复。'),
    );
    const tsAct = el(
      'button',
      `hub-big-btn${isTsBridge ? '' : ' is-primary'}`,
      !ts.installed
        ? (busyKey === 'ts-win' ? '正在打开安装…' : '一键安装 Tailscale')
        : !tsReady
          ? '打开并登录 Tailscale'
          : isTsBridge
            ? '✓ 正在使用此线路'
            : (busyKey === 'ts-start' ? '正在切换…' : '开始连接（稳连）'),
    );
    tsAct.type = 'button';
    tsAct.disabled = isTsBridge || (tsReady && Boolean(opts.isCloudBlocked?.()));
    tsAct.addEventListener('click', () => {
      if (!ts.installed) {
        void runBusy('ts-win', async () => {
          const r = await ipc.hubHelperAction('tailscale_winget');
          opts.showToast(r.message);
        });
      } else if (!tsReady) {
        void runBusy('ts-gui', async () => {
          const r = await ipc.hubHelperAction('tailscale_launch_gui');
          opts.showToast(r.message);
        });
      } else {
        if (guardCloudConnect()) return;
        void runBusy('ts-start', async () => {
          const r = await ipc.hubServiceAction('muse-mcp', 'start_local');
          opts.showToast(r.message);
          await opts.onRefreshMainState();
        });
      }
    });
    tsCard.appendChild(tsAct);
    if (!ts.installed) {
      const bWeb = el('button', 'micro-btn', '去官网下载');
      bWeb.type = 'button';
      bWeb.addEventListener('click', () => void ipc.hubHelperAction('tailscale_open_download').then((r) => opts.showToast(r.message)));
      tsCard.appendChild(bWeb);
    } else if (!tsReady) {
      const bRef = el('button', 'micro-btn', '登录好了，点此刷新');
      bRef.type = 'button';
      bRef.addEventListener('click', () => void refresh(false).then(() => opts.showToast('已重新检查 Tailscale 状态')));
      tsCard.appendChild(bRef);
    }

    // Card 2: No-registration line
    const cfCard = el('section', `hub-card hub-choice-card${isCfBridge ? ' is-active' : ''}`);
    const cfHead = el('div', 'hub-card-head');
    cfHead.append(
      el('span', 'hub-card-title', '免注册线路'),
      el('span', `hub-badge ${isCfBridge ? 'is-ok' : ''}`, isCfBridge ? '连接中' : '免账号'),
    );
    cfCard.append(
      cfHead,
      el('p', 'hub-choice-sub', '10 秒就通，偶尔会断'),
      el('p', 'hub-hint', '不用注册任何账号，点一下等几秒就能把地址粘给 Muse。'),
    );
    const cfAct = el(
      'button',
      'hub-big-btn',
      isCfBridge ? '✓ 正在使用此线路' : (busyKey === 'cf-go' ? '正在连接…' : '10 秒开始连接'),
    );
    cfAct.type = 'button';
    cfAct.disabled = isCfBridge || Boolean(opts.isCloudBlocked?.());
    cfAct.addEventListener('click', () => {
      if (guardCloudConnect()) return;
      void runBusy('cf-go', async () => {
        const r = await ipc.hubServiceAction('muse-mcp', 'start_cloudflare');
        opts.showToast(r.message);
        await opts.onRefreshMainState();
      });
    });
    cfCard.appendChild(cfAct);

    dualGrid.append(tsCard, cfCard);
    root.appendChild(dualGrid);

    // If any connection is already online, ALWAYS let user copy to Muse / test / QR immediately!
    if (mcpUrl) {
      const readyCard = el('section', 'hub-card');
      const head = el('div', 'hub-card-head');
      head.append(
        el(
          'span',
          'hub-card-title',
          isTsBridge
            ? 'Muse 连接地址已就绪（Tailscale 稳连）'
            : isCfBridge
              ? 'Muse 连接地址已就绪（免注册线路）'
              : 'Muse 连接地址已就绪',
        ),
        el('span', 'hub-badge is-ok', '已连接'),
      );
      readyCard.append(head, el('div', 'hub-url-box', mcpUrl));

      const bCopy = el('button', 'hub-big-btn', '一键复制连接地址给 Muse');
      bCopy.type = 'button';
      bCopy.addEventListener('click', () => void ipc.copyTextClipboard(mcpUrl).then((ok) => {
        recent401Alert = false;
        opts.showToast(ok ? '✅ 已复制！打开 Muse 粘贴进去就会看到“已连上”' : '复制失败');
      }));

      const subRow = el('div', 'hub-btn-row');
      const bTest = el('button', 'ctrl-btn', busyKey === 'probe' ? '测速中…' : '测一下通不通');
      bTest.type = 'button';
      bTest.addEventListener('click', () => void runBusy('probe', async () => {
        const targetUrl = latestSnap?.active_mcp_endpoint || mcpUrl;
        const r = await ipc.hubProbeUrl(targetUrl);
        probeText = r.diagnosis;
        opts.showToast(formatIpcError(r.diagnosis));
      }));
      const bQr = el('button', 'ctrl-btn', '弹二维码手机扫');
      bQr.type = 'button';
      bQr.addEventListener('click', () => void showDirectQr('Muse 云电脑连接', mcpUrl, true));
      subRow.append(bTest, bQr);

      readyCard.append(bCopy, subRow);
      if (probeText) appendTechError(readyCard, probeText);
      root.appendChild(readyCard);
    }

    if (activeQrRes && view === 'cloud') {
      renderInlineQrBanner(root);
    }

    // Collapsed generic instructions for other cloud computers
    const otherDet = el('details', 'hub-more');
    otherDet.appendChild(el('summary', 'hub-more-sum', '我用的是别的云电脑'));
    const otherLead = el('p', 'hub-hint', '不管是 Cursor、Claude Code、Cherry Studio 还是其他支持远程工具的云电脑，只要把连接地址粘到对方的工具配置里即可：');
    otherDet.appendChild(otherLead);
    if (mcpUrl) {
      const tplRow = el('div', 'hub-btn-row');
      const tplItems: ReadonlyArray<readonly [string, () => string, string]> = [
        ['复制 Cursor 通用配置', () => buildMcpClientTemplate('cursor', mcpUrl), '已复制 Cursor 通用配置'],
        ['复制 Claude Code 命令', () => buildMcpClientTemplate('claude', mcpUrl), '已复制 Claude Code 配置命令'],
        ['复制 Cherry Studio 配置', () => buildMcpClientTemplate('cherry', mcpUrl), '已复制 Cherry Studio 配置'],
        ['复制测试是否连上指令', () => '请调用 workspace_info 确认你已连上我选好的文件夹', '已复制验证指令，直接发给云电脑 AI 即可'],
      ];
      for (const [label, gen, okMsg] of tplItems) {
        const bt = el('button', 'micro-btn', label);
        bt.type = 'button';
        bt.addEventListener('click', () => void ipc.copyTextClipboard(gen()).then((ok) => opts.showToast(ok ? okMsg : '复制失败')));
        tplRow.appendChild(bt);
      }
      otherDet.appendChild(tplRow);
    } else {
      otherDet.appendChild(el('p', 'hub-hint', '先在上面选一条线路点「开始连接」，连上后这里会自动出现可复制的通用配置。'));
    }
    root.appendChild(otherDet);

    // Advanced troubleshooting neatly tucked away
    const det = el('details', 'hub-more');
    det.appendChild(el('summary', 'hub-more-sum', '连不上或需要改设置？点此展开'));
    const mBody = el('div', 'hub-btn-row');
    const bDns = el('button', 'micro-btn', '去网页开固定域名');
    bDns.type = 'button';
    bDns.addEventListener('click', () => void ipc.hubHelperAction('tailscale_admin_dns').then((r) => opts.showToast(r.message)));
    const bAcl = el('button', 'micro-btn', '去网页开公网权限');
    bAcl.type = 'button';
    bAcl.addEventListener('click', () => void ipc.hubHelperAction('tailscale_admin_acls').then((r) => opts.showToast(r.message)));
    const bCf = el('button', 'micro-btn', snap.cloudflared_installed ? '免注册备用组件已装' : '下载免注册备用组件');
    bCf.type = 'button';
    bCf.disabled = snap.cloudflared_installed;
    bCf.addEventListener('click', () => void runBusy('cf-dl', async () => {
      const r = await ipc.hubHelperAction('cloudflared_download');
      opts.showToast(r.message);
    }));
    const bStop = el('button', 'micro-btn', '停止当前连接');
    bStop.type = 'button';
    bStop.addEventListener('click', () => void runBusy('mcp-off', async () => {
      const r = await ipc.hubServiceAction('muse-mcp', 'unexpose');
      opts.showToast(r.message);
      await opts.onRefreshMainState();
    }));
    mBody.append(bDns, bAcl, bCf, bStop);
    det.appendChild(mBody);
    root.appendChild(det);
  };

  const renderPhoneView = (snap: HubSnapshot, root: HTMLElement) => {
    const ph = snap.phone;
    const readyList = ph.devices.filter((d) => d.state === 'device');
    const unauthList = ph.devices.filter((d) => d.state === 'unauthorized');

    const hero = el('section', 'hub-card hub-hero-card');
    if (readyList.length > 0) {
      hero.append(
        el('div', 'hub-hero-title', `✅ 已连上 ${readyList.length} 台手机！`),
        el('p', 'hub-hint', '手机已经就绪，只要云电脑连上了这台电脑，它就能直接帮你操作手机了。'),
      );
      const list = el('div', 'hub-dev-list');
      for (const d of readyList) {
        list.appendChild(el('div', 'hub-dev-chip is-ok', `📱 ${d.model}（在线就绪${d.serial.includes(':') ? ' · 无线' : ' · 有线'}）`));
      }
      hero.appendChild(list);
      if (readyList.some((d) => !d.serial.includes(':'))) {
        const bWifi = el('button', 'ctrl-btn ctrl-accent', busyKey === 'usb-wifi' ? '正在切换无线模式…' : '📶 一键转无线（拔线不断）');
        bWifi.type = 'button';
        bWifi.addEventListener('click', () => void runBusy('usb-wifi', async () => {
          const r = await ipc.hubAdbUsbToWireless();
          opts.showToast(r.message);
        }));
        hero.appendChild(bWifi);
      }
    } else if (!ph.adb_installed) {
      hero.append(
        el('div', 'hub-hero-title', '第 1 步：下载手机连接组件（约 6 MB）'),
        el('p', 'hub-hint', '电脑需要这个官方小组件才能认出手机。点下面按钮自动下好并解压，不占安装包体积。'),
      );
      const bDl = el('button', 'hub-big-btn', busyKey === 'adb-dl' ? '正在自动下载装好…' : '一键自动下载手机组件');
      bDl.type = 'button';
      bDl.addEventListener('click', () => void runBusy('adb-dl', async () => {
        const r = await ipc.hubHelperAction('adb_download');
        opts.showToast(r.message);
      }));
      const bManual = el('button', 'micro-btn', '下载失败？去官网手动下');
      bManual.type = 'button';
      bManual.addEventListener('click', () => void ipc.openExternalUrl('https://developer.android.com/tools/releases/platform-tools').catch((e) => opts.showToast(formatIpcError(e))));
      hero.append(bDl, bManual);
    } else if (unauthList.length > 0) {
      hero.append(
        el('div', 'hub-hero-title', '📱 请看手机屏幕，点一下「允许」'),
        el('p', 'hub-hint', '电脑已经插上手机了，但手机弹出的「允许调试」还没确认。点完允许再点下面检查。'),
      );
      const bChk = el('button', 'hub-big-btn', '我点好了，重新检测');
      bChk.type = 'button';
      bChk.addEventListener('click', () => void refresh(false).then(() => opts.showToast('已重新检测手机')));
      hero.appendChild(bChk);
    } else {
      hero.append(
        el('div', 'hub-hero-title', '方式一：用数据线把手机插电脑上（最稳）'),
        el('p', 'hub-hint', '1. 手机打开「设置 → 关于手机」，对着「版本号」连点 7 次'),
        el('p', 'hub-hint', '2. 返回打开「开发者选项 → 调试开关」'),
        el('p', 'hub-hint', '3. 手机插上电脑，弹出窗口点「允许」，然后点下面检查'),
      );
      const bChk = el('button', 'hub-big-btn', '插好了，检测我的手机');
      bChk.type = 'button';
      bChk.addEventListener('click', () => void refresh(false).then(() => opts.showToast('已重新检测手机')));
      hero.appendChild(bChk);
    }
    root.appendChild(hero);

    if (ph.adb_installed) {
      const wCard = el('section', 'hub-card');
      wCard.append(
        el('span', 'hub-card-title', '方式二：不想插线？连同一 Wi-Fi 无线连接'),
        el('p', 'hub-hint', '在手机「开发者选项 → 无线调试」里看到一串数字（如 192.168.1.8:5555）填进来点连接即可：'),
      );
      const row = el('div', 'hub-btn-row');
      const addrIn = el('input', 'hub-mini-input');
      addrIn.type = 'text';
      addrIn.placeholder = 'IP:端口（如 192.168.1.8:5555）';
      const pairIn = el('input', 'hub-mini-input');
      pairIn.type = 'text';
      pairIn.maxLength = 6;
      pairIn.placeholder = '首次配对码（选填6位）';
      const bConn = el('button', 'ctrl-btn ctrl-accent', busyKey === 'adb-w' ? '连接中…' : '无线连上');
      bConn.type = 'button';
      bConn.addEventListener('click', () => {
        const a = addrIn.value.trim();
        if (!a) {
          opts.showToast('请先填入手机“无线调试”里的 IP:端口');
          return;
        }
        const code = pairIn.value.trim() || null;
        void runBusy('adb-w', async () => {
          const r = await ipc.hubAdbConnect(a, code);
          opts.showToast(r.message);
        });
      });
      row.append(addrIn, pairIn, bConn);
      wCard.appendChild(row);
      root.appendChild(wCard);

      const footRow = el('div', 'hub-btn-row');
      const bScr = el('button', 'micro-btn', '想在电脑看手机画面？去下免费投屏软件');
      bScr.type = 'button';
      bScr.addEventListener('click', () => void ipc.hubHelperAction('scrcpy_open_download').then((r) => opts.showToast(r.message)));
      footRow.appendChild(bScr);
      root.appendChild(footRow);
    }
  };

  const renderInlineQrBanner = (root: HTMLElement) => {
    if (!activeQrRes) return;
    const res = activeQrRes;
    const box = el('section', 'hub-card hub-qr-card');
    const head = el('div', 'hub-card-head');
    head.style.width = '100%';
    head.append(
      el('span', 'hub-card-title', res.ok ? `📲 「${activeQrName}」手机扫码直连` : `「${activeQrName}」就差一步`),
      (() => {
        const c = el('button', 'micro-btn', '收起');
        c.type = 'button';
        c.addEventListener('click', () => {
          activeQrRes = null;
          activeGatePin = null;
          activeGateSvcId = null;
          renderBody();
        });
        return c;
      })(),
    );
    box.appendChild(head);

    if (res.ok && res.qr_svg && res.url) {
      const stage = el('div', 'hub-qr-stage');
      stage.innerHTML = res.qr_svg;
      box.append(
        stage,
        el(
          'span',
          `hub-badge ${res.is_public ? 'is-warn' : 'is-ok'}`,
          activeGatePin
            ? '🔒 仅同 Wi-Fi 手机可扫 + 已自动加锁（免 Tailscale）'
            : res.is_public
              ? '🌐 公网可扫（切勿发给陌生人）'
              : '🔒 仅你自己的 Tailscale 手机可扫（安全）',
        ),
        el('div', 'hub-url-box', res.url),
      );
      if (activeGatePin) {
        const pinRow = el('div', 'hub-btn-row');
        pinRow.appendChild(el('span', 'hub-pin-badge', `访问口令：${activeGatePin}`));
        const bCopyPin = el('button', 'micro-btn', '复制口令');
        bCopyPin.type = 'button';
        bCopyPin.addEventListener('click', () => void ipc.copyTextClipboard(activeGatePin!).then((ok) => opts.showToast(ok ? '已复制 6 位访问口令' : '复制失败')));
        pinRow.appendChild(bCopyPin);
        if (activeGateSvcId) {
          const sid = activeGateSvcId;
          const bStopGate = el('button', 'micro-btn', '停用安全入口');
          bStopGate.type = 'button';
          bStopGate.addEventListener('click', () => void runBusy(`stop-gate-${sid}`, async () => {
            await ipc.hubStopLanGate(sid);
            activeQrRes = null;
            activeGatePin = null;
            activeGateSvcId = null;
            opts.showToast('已关闭手机扫码访问入口');
          }));
          pinRow.appendChild(bStopGate);
        }
        box.appendChild(pinRow);
      }
      const acts = el('div', 'hub-btn-row');
      const bCopy = el('button', 'ctrl-btn ctrl-accent', '复制网址');
      bCopy.type = 'button';
      bCopy.addEventListener('click', () => void ipc.copyTextClipboard(res.url!).then((ok) => opts.showToast(ok ? '已复制网址' : '复制失败')));
      const bOpen = el('button', 'ctrl-btn', '本机打开');
      bOpen.type = 'button';
      bOpen.addEventListener('click', () => void ipc.openExternalUrl(res.local_url || res.url!).catch((e) => opts.showToast(formatIpcError(e))));
      acts.append(bCopy, bOpen);
      box.appendChild(acts);
    } else {
      box.appendChild(el('p', 'hub-hint', res.message));
      const acts = el('div', 'hub-btn-row');
      if (res.step === 'need_tailscale_install') {
        const b = el('button', 'ctrl-btn ctrl-accent', '一键安装 Tailscale');
        b.type = 'button';
        b.addEventListener('click', () => void runBusy('ts-win', async () => {
          const r = await ipc.hubHelperAction('tailscale_winget');
          opts.showToast(r.message);
        }));
        acts.appendChild(b);
      } else if (res.step === 'need_tailscale_login') {
        const b = el('button', 'ctrl-btn ctrl-accent', '一键打开 Tailscale 登录');
        b.type = 'button';
        b.addEventListener('click', () => void runBusy('ts-gui', async () => {
          const r = await ipc.hubHelperAction('tailscale_launch_gui');
          opts.showToast(r.message);
        }));
        acts.appendChild(b);
      }
      if (res.local_url) {
        const bLoc = el('button', 'ctrl-btn', '先在本机浏览器打开');
        bLoc.type = 'button';
        bLoc.addEventListener('click', () => void ipc.openExternalUrl(res.local_url!).catch((e) => opts.showToast(formatIpcError(e))));
        acts.appendChild(bLoc);
      }
      box.appendChild(acts);
    }
    root.appendChild(box);
  };

  const renderAppsView = (snap: HubSnapshot, root: HTMLElement) => {
    root.appendChild(
      el('p', 'hub-lead', '一键打开电脑里的常用工具（含作者推荐工具），需要时也能生成手机扫码链接：'),
    );

    if (activeQrRes) renderInlineQrBanner(root);

    const rc = opts.getRemoteConfig?.() ?? null;
    const list = snap.services.filter((s) => s.profile.kind !== 'builtin_mcp');
    const gates = snap.active_gates ?? [];
    if (list.length === 0) {
      root.appendChild(el('div', 'hub-soft-note', '你已清空常用工具列表，随时可在下方自己添加电脑里的软件。'));
    }
    for (const svc of list) {
      const prof = svc.profile;
      const dlInfo = resolveToolDownloadInfo(prof, rc);
      const gate = gates.find((g) => g.service_id === prof.id);
      const card = el('section', 'hub-card');
      const head = el('div', 'hub-card-head');
      const badgeCls = gate || svc.tailscale_exposed ? 'is-exposed' : svc.local_online ? 'is-ok' : '';
      const badgeTxt = gate
        ? `同Wi-Fi连接密码: ${gate.pin}`
        : svc.tailscale_exposed
          ? '手机可扫码 ✓'
          : svc.local_online
            ? (prof.kind === 'cli_tool' ? '已装好 ✓' : '本机运行中')
            : '未启动';
      head.append(el('span', 'hub-card-title', prof.name), el('span', `hub-badge ${badgeCls}`, badgeTxt));
      card.appendChild(head);
      if (dlInfo.desc) card.appendChild(el('p', 'hub-hint', dlInfo.desc));

      const row = el('div', 'hub-btn-row');
      if (prof.kind === 'cli_tool') {
        const bCheck = el('button', 'ctrl-btn ctrl-accent', busyKey === 'cmdc-st' ? '查询中…' : '看看还剩几个可用账号');
        bCheck.type = 'button';
        bCheck.addEventListener('click', () => void runBusy('cmdc-st', async () => {
          const r = await ipc.hubServiceAction(prof.id, 'cmdc_status');
          cmdcOut = r.detail || r.message;
          opts.showToast(formatIpcError(r.message));
        }));
        const bFix = el('button', 'ctrl-btn', '卡住了？一键恢复');
        bFix.type = 'button';
        bFix.addEventListener('click', () => void runBusy('cmdc-rs', async () => {
          const r = await ipc.hubServiceAction(prof.id, 'cmdc_reset');
          cmdcOut = r.detail || r.message;
          opts.showToast(formatIpcError(r.message));
        }));
        const bTerm = el('button', 'micro-btn', '开命令窗');
        bTerm.type = 'button';
        bTerm.addEventListener('click', () => void runBusy('cmdc-tm', async () => {
          const r = await ipc.hubServiceAction(prof.id, 'cmdc_terminal');
          opts.showToast(formatIpcError(r.message));
        }));
        const bDelCli = el('button', 'micro-btn', '删除');
        bDelCli.type = 'button';
        bDelCli.addEventListener('click', () => void runBusy(`del-${prof.id}`, async () => {
          const next = snap.services.map((s) => s.profile).filter((p) => p.id !== prof.id);
          await ipc.saveHubServices(next);
          opts.showToast(`已移除 ${prof.name}`);
        }));
        row.append(bCheck, bFix, bTerm, bDelCli);
      } else {
        const bOne = el(
          'button',
          'ctrl-btn ctrl-accent',
          busyKey === `one-${prof.id}`
            ? '正在自动打开并出码…'
            : svc.tailscale_exposed
              ? '看手机二维码'
              : '一键出手机扫码',
        );
        bOne.type = 'button';
        bOne.addEventListener('click', () => {
          if (svc.tailscale_exposed && svc.tailscale_url) {
            void showDirectQr(prof.name, svc.tailscale_url, svc.tailscale_mode === 'funnel', svc.local_url);
          } else {
            void triggerOneClickService(prof.id, prof.name, false);
          }
        });
        row.appendChild(bOne);

        const bLan = el('button', 'ctrl-btn', busyKey === `lan-${prof.id}` ? '开启中…' : '📲 同Wi-Fi直连');
        bLan.type = 'button';
        bLan.addEventListener('click', () => void runBusy(`lan-${prof.id}`, async () => {
          const qr = await ipc.hubStartLanGate(prof.id);
          activeQrName = prof.name;
          activeGatePin = qr.info.pin;
          activeGateSvcId = prof.id;
          activeQrRes = {
            ok: true,
            step: 'ready',
            message: `✅ 已开启「${prof.name}」同 Wi-Fi 连接密码保护`,
            url: qr.primary_url,
            local_url: svc.local_url ?? null,
            qr_svg: qr.qr_svg,
            is_public: false,
          };
          opts.showToast(`同 Wi-Fi 安全码已生成（密码 ${qr.info.pin}）`);
          window.setTimeout(() => {
            body?.querySelector('.hub-qr-card')?.scrollIntoView({ behavior: 'smooth', block: 'center' });
          }, 40);
        }));
        row.appendChild(bLan);

        if (gate) {
          const bStopGate = el('button', 'micro-btn', '关闭同Wi-Fi密码');
          bStopGate.type = 'button';
          bStopGate.addEventListener('click', () => void runBusy(`stop-gate-${prof.id}`, async () => {
            await ipc.hubStopLanGate(prof.id);
            if (activeGateSvcId === prof.id) {
              activeQrRes = null;
              activeGatePin = null;
              activeGateSvcId = null;
            }
            opts.showToast(`已停用「${prof.name}」同 Wi-Fi 扫码入口`);
          }));
          row.appendChild(bStopGate);
        }

        if (svc.local_online && svc.local_url) {
          const bOpen = el('button', 'micro-btn', '本机打开');
          bOpen.type = 'button';
          bOpen.addEventListener('click', () => void ipc.openExternalUrl(svc.local_url!).catch((e) => opts.showToast(formatIpcError(e))));
          row.appendChild(bOpen);
        }

        const bPick = el('button', 'micro-btn', svc.detected_path ? '改程序' : '选程序文件');
        bPick.type = 'button';
        bPick.addEventListener('click', () => void runBusy(`pick-${prof.id}`, async () => {
          const picked = await ipc.pickShortcutTarget('app');
          if (!picked?.path) return;
          const updated: HubServiceProfile[] = snap.services.map((s) =>
            s.profile.id === prof.id ? { ...s.profile, launch_path: picked.path } : s.profile,
          );
          await ipc.saveHubServices(updated);
          opts.showToast(`已记住「${prof.name}」的位置`);
        }));
        row.appendChild(bPick);

        if (svc.tailscale_exposed) {
          const bOff = el('button', 'micro-btn', '关闭手机访问');
          bOff.type = 'button';
          bOff.addEventListener('click', () => void runBusy(`off-${prof.id}`, async () => {
            const r = await ipc.hubServiceAction(prof.id, 'unexpose');
            activeQrRes = null;
            opts.showToast(r.message);
          }));
          row.appendChild(bOff);
        }

        if (prof.id !== 'muse-mcp') {
          const bPort = el('button', 'micro-btn', `端口 ${prof.port}`);
          bPort.type = 'button';
          bPort.title = '修改端口号';
          bPort.addEventListener('click', () => {
            const raw = window.prompt(`修改「${prof.name}」端口号（1~65535）：`, String(prof.port));
            if (raw === null) return;
            const pt = Number.parseInt(raw.trim(), 10);
            if (!Number.isFinite(pt) || pt < 1 || pt > 65535) {
              opts.showToast('请输入有效端口号（1~65535）');
              return;
            }
            void runBusy(`edit-${prof.id}`, async () => {
              const next = snap.services.map((s) =>
                s.profile.id === prof.id ? { ...s.profile, port: pt, tailscale_port: pt } : s.profile,
              );
              await ipc.saveHubServices(next);
              opts.showToast(`已更新「${prof.name}」端口为 ${pt}`);
            });
          });
          row.appendChild(bPort);

          const bDel = el('button', 'micro-btn', '删除');
          bDel.type = 'button';
          bDel.addEventListener('click', () => void runBusy(`del-${prof.id}`, async () => {
            const next = snap.services.map((s) => s.profile).filter((p) => p.id !== prof.id);
            await ipc.saveHubServices(next);
            opts.showToast(`已移除 ${prof.name}`);
          }));
          row.appendChild(bDel);
        }
      }

      if (dlInfo.url) {
        const bDl = el('button', 'micro-btn', '还没有？去下载');
        bDl.type = 'button';
        bDl.addEventListener('click', () => {
          void ipc.openExternalUrl(dlInfo.url!).catch((e) => opts.showToast(formatIpcError(e)));
        });
        row.appendChild(bDl);
      } else {
        row.appendChild(el('span', 'hub-dl-none', '下载地址暂未提供'));
      }

      card.appendChild(row);
      if (prof.kind === 'cli_tool' && cmdcOut) {
        card.appendChild(el('pre', 'hub-pre', cmdcOut));
      }
      root.appendChild(card);
    }

    const addCard = el('section', 'hub-card');
    addCard.appendChild(el('span', 'hub-card-title', '+ 添一个我电脑里的其他软件'));
    const form = el('div', 'hub-add-grid');
    const nameIn = el('input', 'hub-mini-input');
    nameIn.type = 'text';
    nameIn.placeholder = '软件名（如 酒馆 / Ollama）';
    const portIn = el('input', 'hub-mini-input');
    portIn.type = 'number';
    portIn.placeholder = '端口（如 8000）';
    const bAdd = el('button', 'ctrl-btn ctrl-accent', '添加');
    bAdd.type = 'button';
    bAdd.addEventListener('click', () => {
      const nm = nameIn.value.trim();
      const pt = Number.parseInt(portIn.value.trim(), 10);
      if (!nm || !Number.isFinite(pt) || pt < 1 || pt > 65535) {
        opts.showToast('请输入软件名和端口号（1~65535）');
        return;
      }
      void runBusy('add-svc', async () => {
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
            description: `本机端口 ${pt}`,
            guide_url: null,
            pinned_in_menu: false,
          },
        ];
        await ipc.saveHubServices(next);
        opts.showToast(`已添加「${nm}」`);
      });
    });
    form.append(nameIn, portIn, bAdd);
    addCard.appendChild(form);
    if (snap.presets && snap.presets.length > 0) {
      const preRow = el('div', 'hub-btn-row');
      for (const preset of snap.presets) {
        const exists = snap.services.some((s) => s.profile.id === preset.id || s.profile.port === preset.port);
        const bp = el('button', 'micro-btn', exists ? `✓ ${preset.name}` : `+ ${preset.name} (${preset.port})`);
        bp.type = 'button';
        bp.disabled = exists;
        bp.title = preset.description;
        bp.addEventListener('click', () => void runBusy(`pre-${preset.id}`, async () => {
          const next = [...snap.services.map((s) => s.profile), preset];
          await ipc.saveHubServices(next);
          opts.showToast(`已快速添加「${preset.name}」`);
        }));
        preRow.appendChild(bp);
      }
      addCard.appendChild(preRow);
    }
    root.appendChild(addCard);
  };

  const renderBody = () => {
    if (!body) return;
    body.replaceChildren();
    if (!latestSnap) {
      body.appendChild(el('p', 'hub-hint', '正在检查你的电脑和手机状态，请稍等 1 秒…'));
      return;
    }
    if (view === 'home') renderHomeView(latestSnap, body);
    else if (view === 'cloud') renderCloudView(latestSnap, body);
    else if (view === 'phone') renderPhoneView(latestSnap, body);
    else renderAppsView(latestSnap, body);
  };

  const refresh = async (silent = false, force = false): Promise<boolean> => {
    if (!isTauriRuntime()) return false;
    if (refreshInFlight && !force) {
      return refreshInFlight;
    }
    let run: Promise<boolean> | null = null;
    run = (async () => {
      try {
        latestSnap = await ipc.getHubSnapshot(force);
        if (modal && !modal.hidden) renderBody();
        return true;
      } catch (e) {
        if (!silent) opts.showToast(`检查失败：${formatIpcError(e)}`);
        return false;
      } finally {
        if (refreshInFlight === run) refreshInFlight = null;
      }
    })();
    refreshInFlight = run;
    return run;
  };

  const onTunnelState = (st: TunnelState) => {
    if (latestSnap) {
      if (st.phase === 'Online' || st.phase === 'Probing') {
        const prevPub = latestSnap.active_mcp_public_url;
        if (prevPub !== st.public_url) {
          const tokPart = latestSnap.active_mcp_endpoint?.match(/\/mcp\/[^/?#]+$/)?.[0] ?? '';
          latestSnap = {
            ...latestSnap,
            active_mcp_public_url: st.public_url,
            active_mcp_endpoint: tokPart ? `${st.public_url.replace(/\/+$/, '')}${tokPart}` : latestSnap.active_mcp_endpoint,
          };
          probeText = '';
          if (modal && !modal.hidden) renderBody();
        }
      } else if (st.phase === 'Off' || st.phase === 'Error') {
        if (latestSnap.active_mcp_public_url || latestSnap.active_mcp_endpoint) {
          latestSnap = {
            ...latestSnap,
            active_mcp_public_url: null,
            active_mcp_endpoint: null,
          };
          probeText = '';
          if (modal && !modal.hidden) renderBody();
        }
      }
    }
    if (modal && !modal.hidden) {
      if (tunnelSyncTimer !== null) window.clearTimeout(tunnelSyncTimer);
      tunnelSyncTimer = window.setTimeout(() => {
        tunnelSyncTimer = null;
        void refresh(true, false);
      }, 260);
    }
  };

  const open = (target?: HubTabId, autoServiceId?: string) => {
    opts.onOpen?.();
    view = normalizeView(target);
    activeQrRes = null;
    probeText = '';
    syncHeader();
    if (modal) modal.hidden = false;
    renderBody();
    void refresh(false).then(() => {
      if (autoServiceId && latestSnap) {
        const svc = latestSnap.services.find((s) => s.profile.id === autoServiceId);
        if (svc) void triggerOneClickService(svc.profile.id, svc.profile.name, false);
      }
    });
  };

  const close = () => {
    if (modal) modal.hidden = true;
  };

  backBtn?.addEventListener('click', () => {
    view = 'home';
    activeQrRes = null;
    syncHeader();
    renderBody();
  });
  document.getElementById('btn-hub-refresh')?.addEventListener('click', () => {
    void refresh(false, true).then((ok) => {
      if (ok) opts.showToast('已刷新最新状态');
    });
  });
  document.getElementById('btn-close-hub-wizard')?.addEventListener('click', close);
  document.getElementById('btn-open-hub-wizard')?.addEventListener('click', () => open('home'));
  document.getElementById('btn-open-hub-qr')?.addEventListener('click', () => open('apps'));

  window.setTimeout(() => void refresh(true), 350);

  return {
    open,
    close,
    refresh,
    onTunnelState,
    onRemoteConfigUpdated: () => {
      if (modal && !modal.hidden) {
        void refresh(true, false);
        renderBody();
      }
    },
    onUnauthorized: () => {
      recent401Alert = true;
      if (modal && !modal.hidden && view === 'cloud') renderBody();
    },
    isOpen: () => Boolean(modal && !modal.hidden),
  };
}

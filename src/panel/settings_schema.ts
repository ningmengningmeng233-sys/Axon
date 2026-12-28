type OptPair = readonly [string, string];

type SettingItemDef =
  | readonly ['sw', string, string, string, boolean?]
  | readonly ['sel', string, string, string, ReadonlyArray<OptPair>, string?]
  | readonly ['rng', string, string, string, number, number, number, number, string, string, string?, boolean?]
  | readonly ['raw', string];

interface SettingGroupDef {
  id: string;
  title: string;
  summaryId: string;
  summary: string;
  expanded?: boolean;
  items: ReadonlyArray<SettingItemDef>;
}

const S_CLS = 'settings-item';
const si = (gid: string, kw: string, body: string, idAttr = '', hidden = false) =>
  `<div${idAttr ? ` id="${idAttr}"` : ''} class="${S_CLS}" data-search-item="${gid}" data-search-keywords="${kw}"${hidden ? ' hidden' : ''}>${body}</div>`;
const lbl = (t: string) => `<span class="settings-item-label">${t}</span>`;
const bt = (id: string, cls: string, txt: string, attr = '') =>
  `<button${id ? ` id="${id}"` : ''} class="${cls}" type="button"${attr}>${txt}</button>`;
const mb = (id: string, txt: string, attr = '') => bt(id, 'micro-btn', txt, attr);
const cpIco = '<span class="lg-copy-ico" aria-hidden="true"><svg viewBox="0 0 16 16"><use href="#i-cp"/></svg></span>';
const cpBt = (id: string, cls: string, txt: string, hidden = false) =>
  bt(id, `${cls} lg-copy-btn`, `${cpIco}<span>${txt}</span>`, hidden ? ' hidden' : '');
const segHtml = (id: string, cls: string, aria: string, attr: string, items: ReadonlyArray<readonly [string, string, boolean?]>) =>
  `<div${id ? ` id="${id}"` : ''} class="${cls}" role="group" aria-label="${aria}">${items.map(([v, t, on]) => `<button class="seg-btn${on ? ' active' : ''}" type="button" data-${attr}="${v}" aria-pressed="${Boolean(on)}">${t}</button>`).join('')}</div>`;
const selHtml = (id: string, opts: ReadonlyArray<OptPair>, style?: string) =>
  `<select id="${id}"${style ? ` style="${style}"` : ''}>${opts.map(([v, l]) => `<option value="${v}">${l}</option>`).join('')}</select>`;
const rowItem = (gid: string, kw: string, label: string, ctrl: string, idAttr?: string) =>
  si(gid, kw, `<div class="settings-item-row">${lbl(label)}${ctrl}</div>`, idAttr);
const detItem = (gid: string, kw: string, summary: string, body: string, id?: string) =>
  `<details${id ? ` id="${id}"` : ''} class="${S_CLS} sub-details" data-search-item="${gid}" data-search-keywords="${kw}"><summary class="details-summary">${summary}</summary>${body}</details>`;
const radioOpt = (val: string, title: string, sub?: string) =>
  `<label class="opt"><input type="radio" name="tunnel" value="${val}" /><span><strong>${title}</strong>${sub ? `<small>${sub}</small>` : ''}</span></label>`;
const actCard = (t: string, stId: string, stTxt: string, btn: string) =>
  `<div class="row-between"><div><div class="small bold">${t}</div><div id="${stId}" class="muted small">${stTxt}</div></div>${btn}</div>`;

export const SETTINGS_GROUPS: ReadonlyArray<SettingGroupDef> = [
  {
    id: 'general',
    title: '常规与快捷键',
    summaryId: 'summary-general',
    summary: 'Ctrl+Shift+Space',
    expanded: true,
    items: [
      ['raw', rowItem('general', '呼出 快捷键 shortcut 热键 Ctrl+Shift+Space', '全局呼出快捷键', `<div class="inline-field"><input id="input-toggle-shortcut" type="text" value="Ctrl+Shift+Space" placeholder="如 Ctrl+Shift+Space 或 Ctrl+Shift+L" />${mb('btn-save-shortcut', '应用')}</div>`)],
      ['sel', 'sel-onboarding-profile', '使用场景', '场景 模式 引导 首页 额度 连接', [['quota', '看额度和花费'], ['bridge', '让 AI 安全操作文件夹'], ['full', '两个都要']]],
      ['sel', 'sel-ui-locale', '界面语言', '语言 language locale', [['zh-CN', '简体中文（默认）'], ['en', 'English']]],
      ['raw', rowItem('general', '更新 升级 自动 版本 检查 update', '软件更新策略', `<div class="inline-field">${selHtml('sel-update-policy', [['notify', '发现新版本提醒（默认）'], ['auto', '自动检查并提示升级'], ['off', '关闭自动检查']])}${mb('btn-check-update', '检查更新')}</div>`)],
      ['sw', 'opt-autostart', '开机自动运行', '开机 自启 启动 autostart'],
      ['sw', 'opt-keep-awake', '连接或跑任务期间防止系统休眠', '防休眠 锁屏 断联 挂机 sleep', true],
      ['sel', 'sel-default-period', '默认统计周期', '默认 周期 统计 今日 本周 本月', [['today', '今日'], ['last7d', '近 7 天'], ['last30d', '近 30 天'], ['all', '全部']]],
      ['sel', 'sel-currency', '计价币种', '货币 人民币 美元 CNY USD', [['CNY', '¥ CNY（人民币）'], ['USD', '$ USD（美元）']]],
      ['sel', 'sel-refresh-interval', '监控刷新间隔', '刷新 间隔 频率 监控', [['30', '30 秒'], ['60', '60 秒（默认）'], ['120', '2 分钟'], ['300', '5 分钟']]],
      ['raw', `<div id="engine-center-host" class="${S_CLS} eng-card" data-search-item="general" data-search-keywords="引擎 版本 升级 tokscale mihomo cloudflared gemini 崩溃 诊断"></div>`],
      ['raw', detItem('general', '运行 日志 脱敏 debug 诊断包', '运行日志（已脱敏）', `<div class="row-actions wrap" style="margin-top:6px">${mb('btn-refresh-logs', '刷新日志')}${mb('btn-open-log-dir', '打开日志目录')}${cpBt('btn-copy-diag', 'micro-btn', '复制脱敏诊断摘要')}${mb('btn-export-diag-bundle', '导出脱敏诊断包')}</div><pre id="raw-log-box" class="code-box log-box">点击「刷新日志」查看最新记录</pre>`, 'log-details')],
    ],
  },
  {
    id: 'window',
    title: '窗口形态与悬浮球',
    summaryId: 'summary-window',
    summary: '普通窗口',
    items: [
      ['raw', si('window', '窗口 置顶 普通 贴桌面 三态 topmost desktop', lbl('主面板窗口层级') + segHtml('window-behavior-seg', 'seg-3', '主面板窗口层级', 'win-behavior', [['topmost', '⇧ 悬浮置顶'], ['normal', '▫ 普通窗口', true], ['desktop', '⇩ 贴桌面']]))],
      ['sw', 'opt-show-ball', '桌面显示 WebGL 悬浮球', '悬浮球 桌面 显示'],
      ['sw', 'opt-task-watchdog', '后台 AI 任务完成自动轻提醒', '完成 提醒 盯梢 后台 任务', true],
      ['sw', 'opt-task-watchdog-sound', '完成提醒附带轻提示音', '提醒 提示音 声音 静音', true],
      ['raw', rowItem('window', '预算 警戒线 花费 限额 每日', '每日花费警戒线（0 为关闭）', `<div style="display:flex;gap:6px;align-items:center">${selHtml('sel-budget-currency', [['CNY', '¥ CNY'], ['USD', '$ USD']], 'width:86px')}<input id="input-daily-budget" type="number" min="0" max="1000000" step="10" placeholder="0" style="width:82px" /></div>`)],
      ['raw', si('window', '右键 菜单 快捷 自定义 控制中心 桥接 软件 文件夹 网址', `<div class="settings-item-row"><div class="cc-entry-meta">${lbl('右键快捷菜单')}<span id="ball-menu-shortcuts-count" class="cc-entry-badge">已选 4 项</span></div>${bt('btn-open-menu-editor', 'ctrl-btn', '管理快捷项 ›')}</div>`, 'ball-menu-shortcuts-entry')],
      ['sw', 'opt-edge-peek', '悬浮球贴边闲置 3 秒半隐', '贴边 半隐 悬浮球'],
      ['sw', 'opt-hide-fs', '全屏应用时自动躲避', '全屏 躲避 隐藏'],
      ['sw', 'opt-stealth', '录屏 / 会议防窥隐身', '录屏 会议 防窥 隐身'],
      ['raw', si('window', '悬浮球 皮肤 黑曜 光棱 prism 极光 星河 琉璃 图片 预览 变色 试色', `<div class="row-between">${lbl('悬浮球皮肤与用量变色预览')}${mb('btn-clear-custom-skin', '恢复内置', ' hidden')}</div><div id="orb-preview-studio" class="orb-preview-studio"><div id="orb-preview-stage" class="orb-preview-stage" title="移动鼠标体验 3D 光学反光"><canvas id="orb-preview-canvas" class="orb-preview-canvas" width="256" height="256"></canvas><img id="orb-preview-img" class="orb-preview-img" alt="自定义悬浮球预览" hidden /></div><div class="orb-preview-info"><div class="orb-preview-head"><span id="orb-preview-name" class="orb-preview-name">黑曜光棱</span><span id="orb-preview-tag" class="orb-preview-tag">项目图标款</span></div><div id="orb-preview-desc" class="orb-preview-desc">点下方档位试看用量变色，悬停皮肤实时放大</div><div id="orb-usage-demo" class="orb-usage-demo" role="group" aria-label="用量变色实时预览"></div></div></div><div id="skin-grid" class="skin-grid"></div><div class="settings-item-row" style="margin-top:8px">${lbl('悬浮球体积')}${segHtml('seg-ball-size', 'seg-group seg-ball-size', '悬浮球体积', 'ball-size', [['sm', '小巧'], ['md', '标准', true], ['lg', '醒目']])}</div>`)],
    ],
  },
  {
    id: 'appearance',
    title: '外观与磨砂玻璃',
    summaryId: 'summary-appearance',
    summary: '烟熏玻璃',
    items: [
      ['raw', si('appearance', '皮肤 主题 预设 黑曜 暖炭 白昼 烟熏 光学 玻璃', `${lbl('精选皮肤（4 套）')}<div id="theme-preset-chips" class="theme-preset-grid"></div>`)],
      ['rng', 'slider-glass-opacity', '玻璃透明度', '透明 透明度 glass opacity', 15, 100, 1, 68, 'val-glass-opacity', '68%', 'glass-opacity-row'],
      ['rng', 'slider-glass-blur', '玻璃模糊度', '模糊 磨砂 blur', 0, 64, 1, 32, 'val-glass-blur', '32px', 'glass-blur-row'],
      ['rng', 'slider-ui-zoom', '界面缩放', '缩放 比例 zoom', 75, 150, 5, 100, 'val-ui-zoom', '100%'],
      ['sel', 'sel-windows-backdrop', 'Windows 失焦通透材质', 'Windows 材质 失焦 通透 acrylic blur', [['acrylic', 'Acrylic 亚克力磨砂'], ['blur', 'Blur 高斯通透']]],
      ['raw', rowItem('appearance', '强调色 颜色 accent', '自定义强调色', `<div class="inline-field"><input id="input-accent-color" type="color" value="#b7ead4" />${mb('btn-reset-accent', '重置')}</div>`)],
      ['raw', rowItem('appearance', '背景图 壁纸 图片', '自定义玻璃背景图', `<div class="inline-field"><label class="micro-btn upload-label" for="input-bg-image">选图</label><input id="input-bg-image" type="file" accept="image/*" hidden />${mb('btn-clear-bg-image', '清除', ' hidden')}</div>`)],
      ['rng', 'slider-bg-opacity', '背景图透明度', '背景图 透明度', 0, 100, 1, 28, 'val-bg-opacity', '28%', 'bg-opacity-row', true],
      ['raw', rowItem('appearance', '梦境 换肤 Prism 动态 壁纸 工作台 dreamskin', '梦境换肤 Prism（跨端动态壁纸工作台）', mb('btn-open-dreamskin', '一键打开'))],
    ],
  },
  {
    id: 'modules',
    title: '首页模块与排序',
    summaryId: 'summary-modules',
    summary: '5/5 显示',
    items: [
      ['raw', `<div class="row-between ${S_CLS}" data-search-item="modules" data-search-keywords="模块 排序 拖拽 显隐 首页"><span class="muted small">勾选控制显隐，按住手柄上下拖拽重排</span>${mb('btn-reset-modules', '恢复默认')}</div>`],
      ['raw', '<div id="module-pref-list" class="module-pref-list" data-search-item="modules" data-search-keywords="总览 额度 工具 热力图 会话"></div>'],
    ],
  },
  {
    id: 'monitor',
    title: 'AI 监控与额度账号',
    summaryId: 'summary-monitor',
    summary: '全机扫描',
    items: [
      ['raw', si('monitor', 'tokscale 扫描 Ollama LM Studio 全机', actCard('全机 AI 扫描引擎', 'scan-engine-status', '检测中…', bt('btn-force-scan', 'ctrl-btn ctrl-accent', '立即全机扫描')))],
      ['raw', si('monitor', '1.0 旧版 智枢 导入', actCard('智枢旧版数据导入', 'legacy-preview', '仅导入文件夹与连接设置（不改文件）', mb('btn-import-legacy', '导入')), 'legacy-banner')],
      ['sel', 'sel-relay-percent', '中转站费用折算比例', '中转 折扣 费用 费率 relay', [['100', '100%（官方原价）'], ['50', '50%（五折）'], ['20', '20%（两折）'], ['10', '10%（一折）']]],
      ['sw', 'opt-cred-scan', '允许读取本机 AI 客户端额度', '第三方 客户端 额度 读取 扫描 claude codex'],
      ['raw', '<div class="muted small" style="padding:2px 0 4px">本机读取 DSH、Z Code 等配置查余额，绝不上传或保存任何账号密码</div>'],
      ['raw', si('monitor', '额度 凭据 Claude Codex Antigravity Cursor DeepSeek MiniMax Kimi GLM OpenRouter Copilot', `${lbl('套餐额度凭据配置（加密存入本地保险库）')}<div id="limit-creds-list" class="limit-creds-list"></div>`)],
    ],
  },
  {
    id: 'bridge',
    title: '连接线路、安全规则与导出',
    summaryId: 'summary-bridge',
    summary: '连接 · 线路 · 导出',
    items: [
      ['raw', si('bridge', '连接 远程 线路 ngrok tailscale frpc bore 代理',
        lbl('连接线路设置')
        + radioOpt('ngrok', '固定域名线路', '内置直连')
        + `<div id="box-ngrok" class="sub-box"><input id="input-ngrok-token" type="password" placeholder="粘贴固定线路连接密码" /><input id="input-ngrok-domain" type="text" placeholder="固定域名（可选）" /><div class="row-actions">${selHtml('sel-proxy-mode', [['auto', '自动探测代理'], ['direct', '强制直连'], ['system', '跟随系统代理（无代理时暂停套餐查询）']])}${bt('btn-save-ngrok', 'btn-pri nowrap', '保存')}</div></div>`
        + radioOpt('cloudflare', '免注册备用线路', '10 秒直连或固定域名')
        + `<div id="box-cloudflare" class="sub-box" hidden><label class="switch-row"><input id="chk-cf-named" type="checkbox" /><span class="small">使用固定域名模式</span></label><label class="switch-row"><input id="chk-cf-http2" type="checkbox" /><span class="small">HTTP/2 兼容防断流</span></label><div id="cf-token-row" class="cf-named-fields" hidden><input id="input-cf-token" type="password" placeholder="备用线路连接密码" /><div class="row-actions"><input id="input-cf-public-url" type="text" placeholder="固定域名，如 ai.yourdomain.com" />${bt('btn-save-cf', 'btn-pri nowrap', '保存')}</div></div></div>`
        + radioOpt('tailscale', 'Tailscale 加密线路', '本机零配置固定地址')
        + radioOpt('custom', '自建中转线路（frpc / bore）')
        + `<div id="box-custom" class="sub-box" hidden><input id="input-custom-url" type="text" placeholder="公网地址 https://…" /><input id="input-custom-cfg" type="text" placeholder="frpc.toml（可选）" />${bt('btn-save-custom', 'btn-pri', '保存自建')}</div>`
        + radioOpt('none', '仅本机使用（不联网）'),
        'tunnel-config-sec',
      )],
      ['sw', 'opt-auto-connect', '打开软件时自动恢复上次连接', '连接 启动 自动 线路'],
      ['sw', 'opt-auto-reconnect', '连接异常掉线时自动重连', '断线 自动 重连'],
      ['sw', 'opt-auto-ro', '只看不改的安全命令自动放行', '只读 命令 自动 放行 权限'],
      ['sw', 'opt-auto-write', '普通文件修改自动放行', '普通 文件 修改 自动 放行 权限'],
      ['raw', si('bridge', '网络 自诊 Clash 代理 443', `<div class="row-actions wrap">${bt('btn-run-diag', 'ctrl-btn ctrl-accent', '网络自诊（代理 / 443）')}${cpBt('btn-copy-clash', 'ctrl-btn', '复制代理直连规则', true)}</div><div id="diag-output-wrap" hidden><div id="diag-output" class="code-box"></div></div>`)],
      ['raw', detItem('bridge', '文件夹 规矩 ignore rules.md 禁读', '文件夹安全规矩 (.axon/ignore &amp; rules.md) <span id="rules-active-source" class="etag-inline">未配置</span>', `<div class="rules-editor-box"><div id="ignore-presets-grid" class="ignore-presets-grid"></div><label class="field-label" for="rules-ignore-input">.axon/ignore</label><textarea id="rules-ignore-input" rows="3" spellcheck="false" placeholder="每行一条，如 *.key"></textarea><label class="field-label" for="rules-md-input">.axon/rules.md</label><textarea id="rules-md-input" rows="4" spellcheck="false" placeholder="项目红线规矩…"></textarea>${bt('btn-save-rules', 'btn-pri', '保存项目规矩')}</div>`, 'rules-accordion')],
      ['raw', detItem('bridge', '配对 客户端 6位', '5 分钟临时配对码（免复制长密码）', `<div class="row-actions" style="margin-top:6px">${mb('btn-start-oauth', '开启 5 分钟配对码')}<span id="oauth-pin-badge" class="pin-badge" hidden></span></div><ul id="oauth-client-list" class="mini-list"></ul>`)],
      ['raw', detItem('bridge', '快照 撤回 还原 checkpoint 文件 变更历史', '文件快照：按步骤还原最近修改', `<div class="row-between" style="margin-top:6px"><span class="muted small">点击对应记录可恢复改动前内容</span>${mb('btn-refresh-checkpoints', '刷新')}</div><div id="checkpoint-undo-list" class="checkpoint-undo-list"><div class="muted small">暂无可还原记录</div></div>`, 'checkpoints-details')],
      ['raw', si('bridge', '账单 导出 CSV JSON HTML 报表', `${lbl('导出全机 AI 用量账单')}<div class="export-row">${selHtml('sel-export-period', [['last30d', '近 30 天'], ['today', '今日'], ['last7d', '近 7 天'], ['all', '全部历史']])}${[['csv', 'CSV', 'ctrl-btn'], ['json', 'JSON', 'ctrl-btn'], ['html', 'HTML 账单', 'ctrl-btn ctrl-accent']].map(([f, t, c]) => bt('', `${c} export-btn`, t, ` data-export-format="${f}"`)).join('')}</div>`)],
    ],
  },
  {
    id: 'labs',
    title: '实验室 / 高级',
    summaryId: 'summary-labs',
    summary: '边缘条 · 探针 · 网关',
    expanded: false,
    items: [
      ['sw', 'opt-edge-dock', '启用屏幕侧边停靠条', '侧边 停靠 边缘 条 edge dock 实验室 高级'],
      ['sel', 'sel-edge-dock-side', '侧边停靠位置', '侧边 停靠 左 右 edge dock 实验室 高级', [['right', '屏幕右侧（默认）'], ['left', '屏幕左侧']], 'edge-dock-side-row'],
      ['raw', si('labs', '实验室 高级 指纹 探针 网页额度 网关 隧道 frpc bore', `<div class="labs-hint-box"><div class="small bold">高级与实验能力说明</div><div class="muted small">模型指纹探针（用量统计 → 模型验真）、网页额度本地网关（主视图 → 网页额度）及自建中转线路（连接与导出 → frpc / bore）均默认就绪，按需使用即可。</div></div>`, 'labs-entries-hint')],
    ],
  },
];

function renderItem(gid: string, item: SettingItemDef): string {
  if (item[0] === 'raw') return item[1];
  if (item[0] === 'sw') {
    const [, id, label, kw, checked] = item;
    return `<label class="ios-row ${S_CLS}" data-search-item="${gid}" data-search-keywords="${kw}"><span>${label}</span><input id="${id}" class="ios-switch" type="checkbox"${checked ? ' checked' : ''} /></label>`;
  }
  if (item[0] === 'sel') {
    const [, id, label, kw, opts, rowId] = item;
    return rowItem(gid, kw, label, selHtml(id, opts), rowId);
  }
  const [, id, label, kw, min, max, step, val, valId, valTxt, rowId, hidden] = item;
  return `<div${rowId ? ` id="${rowId}"` : ''} class="settings-slider-item ${S_CLS}" data-search-item="${gid}" data-search-keywords="${kw}"${hidden ? ' hidden' : ''}><span class="slider-title">${label}</span><input id="${id}" type="range" min="${min}" max="${max}" step="${step}" value="${val}" /><span id="${valId}" class="slider-value">${valTxt}</span></div>`;
}

export function renderSettingsSections(host: HTMLElement | null): void {
  if (!host || host.firstElementChild) return;
  host.innerHTML = SETTINGS_GROUPS.map((g) => {
    const exp = Boolean(g.expanded);
    return `<section class="settings-collapsible-group${exp ? ' expanded' : ''}" data-settings-group="${g.id}"><button class="settings-section-toggle" type="button" aria-expanded="${exp}"><span class="settings-section-title">${g.title}</span><span class="settings-section-meta"><span id="${g.summaryId}" class="settings-section-summary">${g.summary}</span><span class="settings-section-chevron">▾</span></span></button><div class="accordion-animated-container${exp ? '' : ' hidden'}"><div class="accordion-animation-inner settings-group-body">${g.items.map((it) => renderItem(g.id, it)).join('')}</div></div></section>`;
  }).join('');
}

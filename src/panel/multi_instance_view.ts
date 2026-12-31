// 客户端多开管理器主面板视图（按需懒加载，适配 420×640 窄窗与宽屏双列）。
// 遵循 DESIGN.md（de-ai-ui + impeccable Operate 模式）：克制、零 Emoji、等宽数字、六态齐全。
import { domBtn, domEl, setAttr } from '../shared/format.ts';
import { renderIcon } from '../shared/icons.ts';
import {
  extractErrorParts,
  formatIpcError,
  ipc,
  isFeatureUnavailableError,
  isTauriRuntime,
  type MultiInstanceAdapterDto,
  type MultiInstanceHealthIssueDto,
  type MultiInstancePreflightResultDto,
  type MultiInstanceRecordDto,
  type MultiInstanceTier,
  type ZcodeRepairPreviewDto,
} from '../shared/ipc.ts';
import { animateSection } from '../shared/motion.ts';

export interface MultiInstanceViewOptions {
  showToast: (msg: string) => void;
  onOpenInstanceRules: (instanceId: string) => void;
  onStatsChange?: (running: number, total: number) => void;
  getRulesEnabled?: () => boolean;
}

export interface MultiInstanceController {
  refresh: (silent?: boolean) => Promise<void>;
  dispose: () => void;
}

export interface TierAdapterGroup {
  tier: MultiInstanceTier;
  title: string;
  subtitle: string;
  adapters: MultiInstanceAdapterDto[];
}

export interface TrashEligibility {
  allowed: boolean;
  reason: string | null;
}

const TIER_META: Readonly<Record<MultiInstanceTier, readonly [string, string]>> = {
  1: ['Tier 1 · 参数级隔离', 'VS Code / Electron 原生数据与扩展目录分离'],
  2: ['Tier 2 · 专用环境变量', '通过独立数据目录环境变量隔离，需留意主配置防串号'],
  3: ['Tier 3 · CLI 配置根', '纯环境变量隔离，支持多终端并发与独立规则'],
  4: ['Tier 4 · 受限自定义模板', '实验性自定义启动模板，受目标程序单实例锁限制'],
};

const INSTALL_KIND_LABEL: Readonly<Record<string, string>> = {
  standard: '标准安装',
  portable: '便携版',
  missing: '未检测到',
  unknown: '待定位',
};

const STATUS_LABEL: Readonly<Record<string, readonly [string, 'ok' | 'idle' | 'warn' | 'err']>> = {
  running: ['运行中', 'ok'],
  stopped: ['未运行', 'idle'],
  unknown: ['运行态未知', 'warn'],
  error: ['异常', 'err'],
};

const SHORTCUT_LABEL: Readonly<Record<string, string>> = {
  ok: '桌面快启正常',
  missing: '未建桌面快启',
  stale: '快启已失效',
  unsupported: '应用内启动',
};

/** 按 Tier 1-4 对 16 款适配器做确定性分组，供 UI 与单测复用。 */
export function groupAdaptersByTier(
  adapters: ReadonlyArray<MultiInstanceAdapterDto>,
): TierAdapterGroup[] {
  const buckets = new Map<MultiInstanceTier, MultiInstanceAdapterDto[]>([
    [1, []],
    [2, []],
    [3, []],
    [4, []],
  ]);
  for (const item of adapters) {
    const tier: MultiInstanceTier =
      item.tier === 1 || item.tier === 2 || item.tier === 3 || item.tier === 4 ? item.tier : 4;
    buckets.get(tier)?.push(item);
  }
  const out: TierAdapterGroup[] = [];
  for (const tier of [1, 2, 3, 4] as const) {
    const list = buckets.get(tier) ?? [];
    if (list.length === 0) continue;
    const [title, subtitle] = TIER_META[tier];
    out.push({ tier, title, subtitle, adapters: list });
  }
  return out;
}

/** 校验实例数据目录是否满足“移入回收站”安全前提（必须受管归属确认且已确认停用）。 */
export function canMoveInstanceToTrash(rec: Pick<MultiInstanceRecordDto, 'ownership_verified' | 'status'>): TrashEligibility {
  if (!rec.ownership_verified) {
    return { allowed: false, reason: '未能确认目录受管归属标记，仅允许解除关联并保留数据' };
  }
  if (rec.status === 'running') {
    return { allowed: false, reason: '实例正在运行，请先退出客户端后再决定是否移入回收站' };
  }
  if (rec.status !== 'stopped') {
    return { allowed: false, reason: '运行状态未知，为防误删运行中数据已禁止回收站操作' };
  }
  return { allowed: true, reason: null };
}

/** 格式化启动耗时反馈。 */
export function formatLaunchLatency(requestMs: number): string {
  const safe = Number.isFinite(requestMs) ? Math.max(0, Math.round(requestMs)) : 0;
  return `${safe} ms`;
}

/** 解析自定义参数行与白名单环境变量输入（每行 KEY=VALUE）。 */
export function parseCustomLaunchExtras(argsText: string, envText: string): {
  args: string[] | null;
  env: Record<string, string> | null;
} {
  const args = argsText
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  const env: Record<string, string> = {};
  for (const line of envText.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const eq = trimmed.indexOf('=');
    if (eq > 0) {
      const k = trimmed.slice(0, eq).trim();
      const v = trimmed.slice(eq + 1).trim();
      if (k) env[k] = v;
    }
  }
  return {
    args: args.length > 0 ? args : null,
    env: Object.keys(env).length > 0 ? env : null,
  };
}

export function createMultiInstanceView(
  host: HTMLElement,
  opts: MultiInstanceViewOptions,
): MultiInstanceController {
  let disposed = false;
  let loading = false;
  let busyId: string | null = null;
  let errorState: { message: string; detail: string | null; liteBlocked?: boolean } | null = null;
  let partialNotice: { title: string; details: string[]; instanceId?: string } | null = null;

  let adapters: MultiInstanceAdapterDto[] = [];
  let instances: MultiInstanceRecordDto[] = [];
  let zcodeMainIssues: MultiInstanceHealthIssueDto[] = [];
  let launchFeedback = new Map<string, string>();

  // 折叠面板状态
  let wizardOpen = false;
  let catalogOpen = false;
  let zcodePanelOpen = false;
  let zcodePreview: ZcodeRepairPreviewDto | null = null;
  let zcodeBusy = false;

  // 新建向导表单状态
  let wizAdapterId = '';
  let wizName = '';
  let wizRootDir = '';
  let wizBinaryPath = '';
  let wizArgsText = '';
  let wizEnvText = '';
  let wizCreateShortcut = true;
  let wizPreflight: MultiInstancePreflightResultDto | null = null;
  let wizBusy = false;

  // 实例内联编辑与安全删除确认状态
  let editingInstId: string | null = null;
  let editAction: 'rename' | 'relocate_binary' | 'relocate_root' = 'rename';
  let editValue = '';
  let removingInstId: string | null = null;
  let removeTrashChecked = false;

  const syncStats = () => {
    const running = instances.filter((r) => r.status === 'running').length;
    opts.onStatsChange?.(running, instances.length);
  };

  const renderIssuePill = (issues: ReadonlyArray<MultiInstanceHealthIssueDto>): HTMLElement => {
    const hasErr = issues.some((x) => x.severity === 'err');
    const hasWarn = issues.some((x) => x.severity === 'warn');
    const cls = hasErr ? 'is-err' : hasWarn ? 'is-warn' : 'is-ok';
    const label = hasErr ? `体检异常 · ${issues.filter((x) => x.severity === 'err').length}` : hasWarn ? `需留意 · ${issues.length}` : '体检正常';
    return domEl('span', `mi-badge ${cls}`, label);
  };

  const openWizardForAdapter = (adapterId: string) => {
    const found = adapters.find((a) => a.adapter_id === adapterId) ?? adapters[0];
    wizAdapterId = found?.adapter_id ?? adapterId;
    const sameCount = instances.filter((r) => r.adapter_id === wizAdapterId).length;
    wizName = found ? `${found.label} #${sameCount + 2}` : `实例 #${instances.length + 2}`;
    wizRootDir = '';
    wizBinaryPath = found?.detected_path ?? '';
    wizArgsText = '';
    wizEnvText = '';
    wizCreateShortcut = true;
    wizPreflight = null;
    wizardOpen = true;
    render();
  };

  const runPreflight = async () => {
    if (!wizAdapterId || !wizName.trim() || !wizRootDir.trim()) {
      opts.showToast('请先选择客户端并填写实例名称与隔离目录');
      return;
    }
    if (!isTauriRuntime()) {
      opts.showToast('干跑预检需在桌面端运行');
      return;
    }
    wizBusy = true;
    render();
    try {
      const extras = parseCustomLaunchExtras(wizArgsText, wizEnvText);
      wizPreflight = await ipc.multiInstancePreflight({
        adapter_id: wizAdapterId,
        name: wizName.trim(),
        root_dir: wizRootDir.trim(),
        binary_path: wizBinaryPath.trim() || null,
        custom_args: extras.args,
        custom_env: extras.env,
      });
      if (wizPreflight.ok) opts.showToast('预检通过，可确认创建实例');
      else opts.showToast('预检发现冲突项，请先按提示处理');
    } catch (err) {
      opts.showToast(`预检失败：${formatIpcError(err)}`);
    } finally {
      wizBusy = false;
      render();
    }
  };

  const runCreate = async () => {
    if (!wizAdapterId || !wizName.trim() || !wizRootDir.trim()) {
      opts.showToast('请先填写完整的实例名称与隔离目录');
      return;
    }
    if (!isTauriRuntime()) {
      opts.showToast('创建实例需在桌面端运行');
      return;
    }
    wizBusy = true;
    partialNotice = null;
    render();
    try {
      const extras = parseCustomLaunchExtras(wizArgsText, wizEnvText);
      const res = await ipc.multiInstanceCreate({
        adapter_id: wizAdapterId,
        name: wizName.trim(),
        root_dir: wizRootDir.trim(),
        binary_path: wizBinaryPath.trim() || null,
        custom_args: extras.args,
        custom_env: extras.env,
        create_shortcut: wizCreateShortcut,
      });
      wizardOpen = false;
      wizPreflight = null;
      if (wizCreateShortcut && !res.shortcut_created && res.shortcut_error) {
        partialNotice = {
          title: `实例「${res.instance.name}」已创建，但桌面快捷方式未生成`,
          details: [res.shortcut_error, ...res.warnings],
          instanceId: res.instance.instance_id,
        };
        opts.showToast('实例已创建，快捷方式需稍后重试');
      } else {
        opts.showToast(`已创建隔离实例「${res.instance.name}」`);
      }
      await refresh(true);
    } catch (err) {
      opts.showToast(`创建实例失败：${formatIpcError(err)}`);
    } finally {
      wizBusy = false;
      render();
    }
  };

  const runHealthCheck = async (instanceId?: string) => {
    if (!isTauriRuntime()) return opts.showToast('只读体检需在桌面端运行');
    busyId = instanceId ?? '__health__';
    render();
    try {
      const report = await ipc.multiInstanceHealthCheck(instanceId ?? null);
      zcodeMainIssues = report.zcode_main_issues ?? [];
      await refresh(true);
      const issueCount =
        report.items.reduce((acc, it) => acc + it.issues.filter((x) => x.severity !== 'ok').length, 0) +
        zcodeMainIssues.filter((x) => x.severity !== 'ok').length;
      opts.showToast(issueCount > 0 ? `体检完成，发现 ${issueCount} 项需留意` : '体检完成，全部实例状态正常');
    } catch (err) {
      opts.showToast(`只读体检失败：${formatIpcError(err)}`);
    } finally {
      busyId = null;
      render();
    }
  };

  const openZcodeRepairPanel = async (instanceId?: string) => {
    zcodePanelOpen = true;
    zcodePreview = null;
    if (!isTauriRuntime()) {
      render();
      return;
    }
    zcodeBusy = true;
    render();
    try {
      zcodePreview = await ipc.multiInstanceZcodeRepairPreview(instanceId ?? null);
    } catch (err) {
      opts.showToast(`读取 ZCode 修复预演失败：${formatIpcError(err)}`);
    } finally {
      zcodeBusy = false;
      render();
    }
  };

  const applyZcodeRepair = async () => {
    const planId = zcodePreview?.repair_plan_id;
    if (!planId || !isTauriRuntime()) return;
    zcodeBusy = true;
    render();
    try {
      const res = await ipc.multiInstanceZcodeRepairApply(planId);
      opts.showToast(res.message || (res.ok ? 'ZCode 主配置修复已完成' : 'ZCode 修复未通过，已自动回滚'));
      zcodePreview = await ipc.multiInstanceZcodeRepairPreview(null);
      await refresh(true);
    } catch (err) {
      opts.showToast(`执行 ZCode 修复失败：${formatIpcError(err)}`);
    } finally {
      zcodeBusy = false;
      render();
    }
  };

  const restoreZcodeBackup = async (backupId: string) => {
    if (!isTauriRuntime()) return;
    zcodeBusy = true;
    render();
    try {
      const res = await ipc.multiInstanceZcodeRepairRestore(backupId);
      opts.showToast(res.message || '已还原 ZCode 主配置备份');
      zcodePreview = await ipc.multiInstanceZcodeRepairPreview(null);
      await refresh(true);
    } catch (err) {
      opts.showToast(`还原 ZCode 备份失败：${formatIpcError(err)}`);
    } finally {
      zcodeBusy = false;
      render();
    }
  };

  const renderHeader = (): HTMLElement => {
    const head = domEl('div', 'mi-head');
    const titleWrap = domEl('div', 'mi-head-left');
    titleWrap.append(domEl('span', 'micro-label', '客户端多开管理器'));
    const runningCount = instances.filter((i) => i.status === 'running').length;
    titleWrap.append(
      domEl(
        'span',
        `mi-badge ${runningCount > 0 ? 'is-ok' : 'is-idle'}`,
        runningCount > 0 ? `运行中 ${runningCount} / ${instances.length}` : `${instances.length} 个实例`,
      ),
    );

    const acts = domEl('div', 'mi-head-actions');
    const healthBtn = domBtn('micro-btn', '体检', () => void runHealthCheck(), busyId === '__health__');
    const zcodeBtn = domBtn('micro-btn', 'ZCode 修复', () => void openZcodeRepairPanel(), zcodeBusy);
    const newBtn = domBtn('ctrl-btn ctrl-accent mi-btn-new', '+ 新建实例', () => {
      if (wizardOpen) {
        wizardOpen = false;
        render();
      } else {
        openWizardForAdapter(wizAdapterId || adapters[0]?.adapter_id || 'vscode');
      }
    });
    acts.append(healthBtn, zcodeBtn, newBtn);
    head.append(titleWrap, acts);
    return head;
  };

  const renderWizard = (): HTMLElement => {
    const box = domEl('section', 'home-card mi-wizard');
    const hd = domEl('div', 'mi-sec-head');
    hd.append(
      domEl('strong', 'mi-sec-title', '新建隔离实例'),
      domBtn('micro-btn', '收起', () => { wizardOpen = false; render(); }),
    );

    const form = domEl('div', 'mi-form');

    // 选择适配器
    const selLabel = domEl('label', 'mi-field');
    selLabel.append(domEl('span', 'mi-label', '目标客户端（16 款适配器）'));
    const sel = document.createElement('select');
    sel.className = 'es-sel mi-input';
    for (const grp of groupAdaptersByTier(adapters)) {
      const og = document.createElement('optgroup');
      og.label = grp.title;
      for (const a of grp.adapters) {
        const opt = document.createElement('option');
        opt.value = a.adapter_id;
        opt.textContent = `${a.label}（${INSTALL_KIND_LABEL[a.install_kind] ?? a.install_kind}）`;
        if (a.adapter_id === wizAdapterId) opt.selected = true;
        og.append(opt);
      }
      sel.append(og);
    }
    sel.addEventListener('change', () => {
      wizAdapterId = sel.value;
      const found = adapters.find((a) => a.adapter_id === wizAdapterId);
      if (found) {
        wizBinaryPath = found.detected_path ?? '';
        const cnt = instances.filter((r) => r.adapter_id === wizAdapterId).length;
        wizName = `${found.label} #${cnt + 2}`;
      }
      wizPreflight = null;
      render();
    });
    selLabel.append(sel);

    const activeAdapter = adapters.find((a) => a.adapter_id === wizAdapterId);
    const noteRow = domEl('div', 'mi-adapter-note');
    if (activeAdapter) {
      noteRow.append(
        domEl('span', 'mi-badge is-idle', activeAdapter.tier_label || `Tier ${activeAdapter.tier}`),
        domEl('span', 'mi-muted', activeAdapter.platform_support),
      );
      if (activeAdapter.macos_keychain_warning) {
        noteRow.append(domEl('div', 'mi-warn-line', activeAdapter.macos_keychain_warning));
      }
      if (activeAdapter.hard_lock_warning) {
        noteRow.append(domEl('div', 'mi-warn-line', activeAdapter.hard_lock_warning));
      }
    }

    const mkInputField = (
      label: string,
      val: string,
      placeholder: string,
      onInput: (v: string) => void,
      skipI18n = false,
    ): HTMLElement => {
      const f = domEl('label', 'mi-field');
      f.append(domEl('span', 'mi-label', label));
      const inp = document.createElement('input');
      inp.type = 'text';
      inp.className = 'es-in mi-input';
      inp.value = val;
      inp.placeholder = placeholder;
      if (skipI18n) setAttr(inp, 'data-i18n-skip', '1');
      inp.addEventListener('input', () => {
        onInput(inp.value);
        wizPreflight = null;
      });
      f.append(inp);
      return f;
    };

    const nameField = mkInputField('实例名称', wizName, '例如：Cursor 工作号', (v) => { wizName = v; }, true);
    const rootField = mkInputField(
      '隔离数据根目录（严禁与其他实例重叠或嵌套）',
      wizRootDir,
      '例如：D:\\AxonInstances\\cursor-work',
      (v) => { wizRootDir = v; },
      true,
    );
    const binField = mkInputField(
      '客户端程序路径（留空使用自动探测）',
      wizBinaryPath,
      '自动探测或填写 .exe / .app 路径',
      (v) => { wizBinaryPath = v; },
      true,
    );

    const adv = domEl('details', 'mi-adv');
    adv.append(domEl('summary', 'mi-adv-sum', '高级选项：白名单参数与进程环境变量'));
    const argsTa = document.createElement('textarea');
    argsTa.className = 'mi-ta';
    argsTa.rows = 2;
    argsTa.placeholder = '每行一条启动参数（按适配器白名单校验，禁止 shell 串）';
    argsTa.value = wizArgsText;
    setAttr(argsTa, 'data-i18n-skip', '1');
    argsTa.addEventListener('input', () => { wizArgsText = argsTa.value; wizPreflight = null; });

    const envTa = document.createElement('textarea');
    envTa.className = 'mi-ta';
    envTa.rows = 2;
    envTa.placeholder = '每行一条 KEY=VALUE（禁止覆写系统关键环境变量）';
    envTa.value = wizEnvText;
    setAttr(envTa, 'data-i18n-skip', '1');
    envTa.addEventListener('input', () => { wizEnvText = envTa.value; wizPreflight = null; });
    adv.append(argsTa, envTa);

    const scLabel = domEl('label', 'mi-chk-row');
    const scChk = document.createElement('input');
    scChk.type = 'checkbox';
    scChk.checked = wizCreateShortcut;
    scChk.addEventListener('change', () => { wizCreateShortcut = scChk.checked; });
    scLabel.append(scChk, domEl('span', undefined, '创建桌面原生快捷方式（仅调用 Axon 快启参数，不改第三方主配置）'));

    form.append(selLabel, noteRow, nameField, rootField, binField, adv, scLabel);

    // 预检结果（Conflict / Ready 状态）
    if (wizPreflight) {
      const pf = domEl('div', `mi-preflight ${wizPreflight.ok ? 'is-ok' : 'is-conflict'}`);
      pf.append(
        domEl(
          'div',
          'mi-pf-title',
          wizPreflight.ok ? '干跑预检通过' : '干跑预检发现冲突，请修正后再创建',
        ),
      );
      for (const b of wizPreflight.blockers) {
        pf.append(domEl('div', 'mi-pf-line is-err', b));
      }
      for (const w of wizPreflight.warnings) {
        pf.append(domEl('div', 'mi-pf-line is-warn', w));
      }
      if (wizPreflight.zcode_conflict_detected) {
        const zcRow = domEl('div', 'mi-pf-zcode');
        zcRow.append(
          domEl('span', undefined, wizPreflight.zcode_conflict_detail || '检测到 ZCode 主配置存在 dataBaseDir 重定向冲突'),
          domBtn('mini-link', '打开独立 ZCode 修复预演', () => void openZcodeRepairPanel()),
        );
        pf.append(zcRow);
      }
      if (wizPreflight.plan_steps.length > 0) {
        const ul = domEl('ul', 'mi-pf-steps');
        for (const st of wizPreflight.plan_steps) ul.append(domEl('li', undefined, st));
        pf.append(ul);
      }
      form.append(pf);
    }

    const actions = domEl('div', 'mi-form-actions');
    actions.append(
      domBtn('micro-btn', wizBusy ? '预检中…' : '干跑预检', () => void runPreflight(), wizBusy),
      domBtn(
        'ctrl-btn ctrl-accent',
        wizBusy ? '创建中…' : '确认创建实例',
        () => void runCreate(),
        wizBusy || (wizPreflight !== null && !wizPreflight.ok),
      ),
    );
    box.append(hd, form, actions);
    return box;
  };

  const renderZcodePanel = (): HTMLElement => {
    const box = domEl('section', 'home-card mi-zcode-panel');
    const hd = domEl('div', 'mi-sec-head');
    hd.append(
      domEl('strong', 'mi-sec-title', 'ZCode 主配置独立修复预演与还原'),
      domBtn('micro-btn', '关闭', () => { zcodePanelOpen = false; render(); }),
    );
    box.append(hd);

    if (zcodeBusy) {
      box.append(domEl('div', 'mi-muted', '正在只读核查 ZCode setting.json 与进程状态…'));
      return box;
    }
    if (!zcodePreview) {
      box.append(
        domEl('div', 'mi-muted', '可在桌面端执行 ZCode 主配置只读预演：绝不强杀进程，先备份再最小变更。'),
        domBtn('micro-btn', '重新预演', () => void openZcodeRepairPanel()),
      );
      return box;
    }

    const p = zcodePreview;
    const grid = domEl('div', 'mi-kv-list');
    const addKv = (k: string, v: string, skip = false) => {
      const row = domEl('div', 'mi-kv');
      const valEl = domEl('span', 'mi-kv-v', v);
      if (skip) setAttr(valEl, 'data-i18n-skip', '1');
      row.append(domEl('span', 'mi-kv-k', k), valEl);
      grid.append(row);
    };
    addKv('配置文件', p.setting_path || '未检测到', true);
    addKv('原 dataBaseDir', p.old_data_base_dir || '未设置（无重定向）', true);
    addKv('修复后目录', p.new_data_base_dir || '恢复默认独立目录', true);
    addKv('历史影响', p.history_impact || '仅移除共享重定向键，原有历史文件保留');
    addKv('进程状态', p.zcode_running ? '检测到 ZCode 正在运行（需先手动退出）' : '已退出');
    addKv('归属核验', p.ownership_confirmed ? '已确认' : '未确认（禁止自动写入）');
    box.append(grid);

    for (const blk of p.blockers) {
      box.append(domEl('div', 'mi-pf-line is-err', blk));
    }

    const actRow = domEl('div', 'mi-form-actions');
    actRow.append(
      domBtn('micro-btn', '重新检查', () => void openZcodeRepairPanel()),
      domBtn(
        'ctrl-btn ctrl-accent',
        '确认备份并执行修复',
        () => void applyZcodeRepair(),
        !p.can_apply || !p.repair_plan_id || p.zcode_running,
      ),
    );
    box.append(actRow);

    if (p.available_backups.length > 0) {
      const bkWrap = domEl('div', 'mi-bk-list');
      bkWrap.append(domEl('div', 'mi-label', '可还原的历史备份'));
      for (const bk of p.available_backups.slice(0, 6)) {
        const row = domEl('div', 'mi-bk-row');
        const idEl = domEl('span', 'mi-mono', bk.backup_id);
        setAttr(idEl, 'data-i18n-skip', '1');
        row.append(
          idEl,
          domBtn('micro-btn', '一键还原', () => void restoreZcodeBackup(bk.backup_id), zcodeBusy),
        );
        bkWrap.append(row);
      }
      box.append(bkWrap);
    }
    return box;
  };

  const renderInstanceCard = (rec: MultiInstanceRecordDto): HTMLElement => {
    const card = domEl('article', 'home-card mi-inst-card');
    card.dataset.instanceId = rec.instance_id;

    const top = domEl('div', 'mi-inst-top');
    const titleGrp = domEl('div', 'mi-inst-title-grp');
    const idxChip = domEl('span', 'mi-idx-chip', `#${rec.display_index}`);
    const nameEl = domEl('strong', 'mi-inst-name', rec.name);
    setAttr(nameEl, 'data-i18n-skip', '1');
    nameEl.title = rec.name;
    const adapterBadge = domEl('span', 'mi-badge is-idle', rec.adapter_label || rec.adapter_id);
    setAttr(adapterBadge, 'data-i18n-skip', '1');
    titleGrp.append(idxChip, nameEl, adapterBadge);

    const [stLabel, stTone] = STATUS_LABEL[rec.status] ?? ['状态未知', 'warn'];
    const stPill = domEl('span', `mi-badge is-${stTone}`, stLabel);
    top.append(titleGrp, stPill);

    const pathRow = domEl('div', 'mi-inst-path');
    const pathTxt = domEl('span', 'mi-mono mi-trunc', rec.root_dir);
    setAttr(pathTxt, 'data-i18n-skip', '1');
    pathTxt.title = rec.root_dir;
    pathRow.append(pathTxt);

    const metaRow = domEl('div', 'mi-inst-meta');
    metaRow.append(renderIssuePill(rec.health_issues));
    metaRow.append(domEl('span', 'mi-badge is-idle', SHORTCUT_LABEL[rec.shortcut_status] ?? rec.shortcut_status));
    const lat = launchFeedback.get(rec.instance_id);
    if (lat) {
      metaRow.append(domEl('span', 'mi-badge is-ok mi-num', `启动 ${lat}`));
    }

    card.append(top, pathRow, metaRow);

    // 体检问题展示
    const nonOkIssues = rec.health_issues.filter((x) => x.severity !== 'ok');
    if (nonOkIssues.length > 0) {
      const issBox = domEl('div', 'mi-issues');
      for (const iss of nonOkIssues) {
        const line = domEl('div', `mi-issue-row is-${iss.severity}`);
        line.append(domEl('strong', undefined, iss.title), domEl('span', undefined, iss.detail));
        if (iss.can_repair_zcode) {
          line.append(domBtn('mini-link', '预演修复', () => void openZcodeRepairPanel(rec.instance_id)));
        }
        issBox.append(line);
      }
      card.append(issBox);
    }

    // 主操作条
    const isBusy = busyId === rec.instance_id;
    const actRow = domEl('div', 'mi-inst-actions');

    const launchBtn = domBtn('ctrl-btn ctrl-accent mi-act-btn', isBusy ? '启动中…' : '一键启动', async () => {
      if (!isTauriRuntime()) return opts.showToast('启动隔离实例需在桌面端运行');
      busyId = rec.instance_id;
      render();
      try {
        const res = await ipc.multiInstanceLaunch(rec.instance_id, null);
        const msText = formatLaunchLatency(res.request_ms);
        launchFeedback.set(rec.instance_id, msText);
        opts.showToast(
          res.warning
            ? `已拉起「${rec.name}」（${msText}）：${res.warning}`
            : `已拉起「${rec.name}」（耗时 ${msText}）`,
        );
        await refresh(true);
      } catch (err) {
        opts.showToast(`启动失败：${formatIpcError(err)}`);
      } finally {
        busyId = null;
        render();
      }
    }, isBusy);
    actRow.append(launchBtn);

    if (rec.rules_capable) {
      const rulesEnabled = opts.getRulesEnabled ? opts.getRulesEnabled() : true;
      const rulesBtn = domBtn(
        'micro-btn',
        rulesEnabled ? '编辑该实例规则' : '实例规则（Full）',
        () => opts.onOpenInstanceRules(rec.instance_id),
      );
      actRow.append(rulesBtn);
    }

    const scAct: 'create' | 'rebuild' = rec.shortcut_status === 'missing' ? 'create' : 'rebuild';
    const scBtn = domBtn(
      'micro-btn',
      scAct === 'create' ? '建桌面快启' : '重建快启',
      async () => {
        if (!isTauriRuntime()) return opts.showToast('管理快捷方式需在桌面端运行');
        busyId = rec.instance_id;
        render();
        try {
          const res = await ipc.multiInstanceShortcutAction(rec.instance_id, scAct);
          opts.showToast(res.message || '桌面快捷方式已更新');
          await refresh(true);
        } catch (err) {
          opts.showToast(`快捷方式操作失败：${formatIpcError(err)}`);
        } finally {
          busyId = null;
          render();
        }
      },
      isBusy,
    );
    actRow.append(scBtn);

    const editBtn = domBtn('micro-btn', '重命名/重定位', () => {
      if (editingInstId === rec.instance_id) {
        editingInstId = null;
      } else {
        editingInstId = rec.instance_id;
        editAction = 'rename';
        editValue = rec.name;
        removingInstId = null;
      }
      render();
    });
    const rmBtn = domBtn('micro-btn mi-danger-btn', '删除', () => {
      if (removingInstId === rec.instance_id) {
        removingInstId = null;
      } else {
        removingInstId = rec.instance_id;
        removeTrashChecked = false;
        editingInstId = null;
      }
      render();
    });
    actRow.append(editBtn, rmBtn);
    card.append(actRow);

    // 内联重命名/重定位面板
    if (editingInstId === rec.instance_id) {
      const edBox = domEl('div', 'mi-inline-box');
      const modeSel = document.createElement('select');
      modeSel.className = 'es-sel mi-input';
      for (const [k, lb] of [
        ['rename', '重命名实例'],
        ['relocate_binary', '重新定位程序路径'],
        ['relocate_root', '重新定位隔离根目录'],
      ] as const) {
        const o = document.createElement('option');
        o.value = k;
        o.textContent = lb;
        if (k === editAction) o.selected = true;
        modeSel.append(o);
      }
      modeSel.addEventListener('change', () => {
        editAction = modeSel.value as 'rename' | 'relocate_binary' | 'relocate_root';
        editValue =
          editAction === 'rename'
            ? rec.name
            : editAction === 'relocate_binary'
              ? (rec.binary_path ?? '')
              : rec.root_dir;
        render();
      });
      const valInp = document.createElement('input');
      valInp.type = 'text';
      valInp.className = 'es-in mi-input';
      valInp.value = editValue;
      setAttr(valInp, 'data-i18n-skip', '1');
      valInp.addEventListener('input', () => { editValue = valInp.value; });

      const saveRow = domEl('div', 'mi-form-actions');
      saveRow.append(
        domBtn('micro-btn', '取消', () => { editingInstId = null; render(); }),
        domBtn('ctrl-btn ctrl-accent', '保存变更', async () => {
          if (!editValue.trim() || !isTauriRuntime()) return;
          busyId = rec.instance_id;
          render();
          try {
            await ipc.multiInstanceUpdate({
              instance_id: rec.instance_id,
              action: editAction,
              name: editAction === 'rename' ? editValue.trim() : null,
              binary_path: editAction === 'relocate_binary' ? editValue.trim() : null,
              root_dir: editAction === 'relocate_root' ? editValue.trim() : null,
            });
            editingInstId = null;
            opts.showToast('实例信息已更新');
            await refresh(true);
          } catch (err) {
            opts.showToast(`更新实例失败：${formatIpcError(err)}`);
          } finally {
            busyId = null;
            render();
          }
        }, isBusy),
      );
      edBox.append(modeSel, valInp, saveRow);
      card.append(edBox);
    }

    // 内联安全删除确认面板
    if (removingInstId === rec.instance_id) {
      const elig = canMoveInstanceToTrash(rec);
      const rmBox = domEl('div', 'mi-inline-box is-danger');
      rmBox.append(
        domEl(
          'div',
          'mi-rm-title',
          '默认仅解除智枢关联并移除桌面快启，账号数据目录原样保留。',
        ),
      );
      const trashRow = domEl('label', 'mi-chk-row');
      const chk = document.createElement('input');
      chk.type = 'checkbox';
      chk.disabled = !elig.allowed;
      chk.checked = elig.allowed && removeTrashChecked;
      chk.addEventListener('change', () => { removeTrashChecked = chk.checked; });
      trashRow.append(chk, domEl('span', undefined, '同时将受管数据目录移入系统回收站（二次确认）'));
      rmBox.append(trashRow);
      if (elig.reason) {
        rmBox.append(domEl('div', 'mi-muted', elig.reason));
      }
      const rmActs = domEl('div', 'mi-form-actions');
      rmActs.append(
        domBtn('micro-btn', '取消', () => { removingInstId = null; render(); }),
        domBtn('ctrl-btn ctrl-danger', removeTrashChecked ? '确认移入回收站并删除' : '确认解除关联', async () => {
          if (!isTauriRuntime()) return;
          busyId = rec.instance_id;
          render();
          try {
            const res = await ipc.multiInstanceRemove(rec.instance_id, elig.allowed && removeTrashChecked);
            removingInstId = null;
            opts.showToast(res.message || '已移除实例关联');
            await refresh(true);
          } catch (err) {
            opts.showToast(`移除实例失败：${formatIpcError(err)}`);
          } finally {
            busyId = null;
            render();
          }
        }, isBusy),
      );
      rmBox.append(rmActs);
      card.append(rmBox);
    }

    return card;
  };

  const renderCatalogSection = (): HTMLElement => {
    const sec = domEl('section', 'home-card mi-catalog');
    const hd = domEl('div', 'mi-sec-head');
    const left = domEl('div', 'mi-head-left');
    left.append(
      domEl('strong', 'mi-sec-title', '支持客户端目录'),
      domEl('span', 'mi-badge is-idle mi-num', `${adapters.length} 款`),
    );
    hd.append(
      left,
      domBtn('micro-btn', catalogOpen ? '收起目录' : '展开全部', () => {
        catalogOpen = !catalogOpen;
        render();
      }),
    );
    sec.append(hd);

    const groups = groupAdaptersByTier(adapters);
    if (!catalogOpen) {
      const chips = domEl('div', 'mi-quick-chips');
      for (const a of adapters.slice(0, 8)) {
        const chip = domBtn('micro-btn mi-chip', a.label, () => openWizardForAdapter(a.adapter_id));
        if (a.install_kind !== 'missing') chip.classList.add('is-detected');
        chips.append(chip);
      }
      sec.append(chips);
      return sec;
    }

    for (const grp of groups) {
      const gEl = domEl('div', 'mi-tier-group');
      gEl.append(
        domEl('div', 'mi-tier-head', grp.title),
        domEl('div', 'mi-muted', grp.subtitle),
      );
      const list = domEl('div', 'mi-adapter-list');
      for (const a of grp.adapters) {
        const row = domEl('div', 'mi-adapter-row');
        const info = domEl('div', 'mi-adapter-info');
        const top = domEl('div', 'mi-adapter-top');
        const lb = domEl('strong', 'mi-adapter-name', a.label);
        setAttr(lb, 'data-i18n-skip', '1');
        const kindBadge = domEl(
          'span',
          `mi-badge ${a.install_kind === 'missing' ? 'is-idle' : 'is-ok'}`,
          INSTALL_KIND_LABEL[a.install_kind] ?? a.install_kind,
        );
        top.append(lb, kindBadge);
        info.append(top);
        if (a.detected_path) {
          const pEl = domEl('div', 'mi-mono mi-trunc', a.detected_path);
          setAttr(pEl, 'data-i18n-skip', '1');
          pEl.title = a.detected_path;
          info.append(pEl);
        }
        const warnText = a.macos_keychain_warning || a.hard_lock_warning || a.limitations[0];
        if (warnText) {
          info.append(domEl('div', 'mi-muted', warnText));
        }
        row.append(info, domBtn('micro-btn', '新建', () => openWizardForAdapter(a.adapter_id)));
        list.append(row);
      }
      gEl.append(list);
      sec.append(gEl);
    }
    return sec;
  };

  const render = () => {
    if (disposed) return;
    host.replaceChildren();
    const wrap = domEl('div', 'mi-wrap');
    wrap.append(renderHeader());

    // Error / Lite 引导状态
    if (errorState) {
      const errBox = domEl('section', 'home-card mi-state-box is-err');
      errBox.setAttribute('role', 'alert');
      errBox.append(domEl('strong', 'mi-sec-title', errorState.liteBlocked ? 'Full 开箱版专属能力' : '读取多开实例失败'));
      errBox.append(domEl('p', 'mi-muted', errorState.message));
      if (errorState.detail && !errorState.liteBlocked) {
        const det = domEl('details', 'tech-details');
        det.append(domEl('summary', undefined, '技术详情'), domEl('pre', undefined, errorState.detail));
        errBox.append(det);
      }
      if (!errorState.liteBlocked) {
        errBox.append(domBtn('micro-btn', '重试', () => void refresh(false)));
      }
      wrap.append(errBox);
      host.append(wrap);
      return;
    }

    // Partial Success 状态条
    if (partialNotice) {
      const pBox = domEl('section', 'home-card mi-state-box is-partial');
      pBox.append(domEl('strong', 'mi-sec-title', partialNotice.title));
      for (const d of partialNotice.details) pBox.append(domEl('div', 'mi-muted', d));
      const pActs = domEl('div', 'mi-form-actions');
      if (partialNotice.instanceId) {
        const iid = partialNotice.instanceId;
        pActs.append(
          domBtn('micro-btn', '重试建快启', async () => {
            try {
              await ipc.multiInstanceShortcutAction(iid, 'create');
              partialNotice = null;
              opts.showToast('桌面快捷方式已创建');
              await refresh(true);
            } catch (err) {
              opts.showToast(`创建快捷方式失败：${formatIpcError(err)}`);
            }
          }),
        );
      }
      pActs.append(domBtn('micro-btn', '知道了', () => { partialNotice = null; render(); }));
      pBox.append(pActs);
      wrap.append(pBox);
    }

    // 全局 ZCode 主配置体检警示条
    const mainWarn = zcodeMainIssues.filter((x) => x.severity !== 'ok');
    if (mainWarn.length > 0 && !zcodePanelOpen) {
      const zBar = domEl('section', 'home-card mi-state-box is-warn');
      zBar.append(
        domEl('strong', 'mi-sec-title', mainWarn[0].title),
        domEl('div', 'mi-muted', mainWarn[0].detail),
        domBtn('micro-btn', '打开独立 ZCode 修复预演', () => void openZcodeRepairPanel()),
      );
      wrap.append(zBar);
    }

    if (wizardOpen) wrap.append(renderWizard());
    if (zcodePanelOpen) wrap.append(renderZcodePanel());

    // Loading 状态
    if (loading && instances.length === 0 && adapters.length === 0) {
      const sk = domEl('section', 'home-card mi-state-box');
      sk.setAttribute('aria-busy', 'true');
      sk.append(
        domEl('span', 'mi-muted', '正在探测本机 AI 客户端与多开实例…'),
        domEl('div', 'skeleton-line'),
        domEl('div', 'skeleton-line'),
      );
      wrap.append(sk);
      host.append(wrap);
      return;
    }

    // Empty / Normal 实例列表
    if (instances.length === 0) {
      const empty = domEl('section', 'home-card mi-empty');
      const ico = domEl('span', 'mi-empty-ico');
      ico.append(renderIcon('apps', { size: 18 }));
      empty.append(
        ico,
        domEl('strong', 'mi-sec-title', '尚未创建多开隔离实例'),
        domEl(
          'p',
          'mi-muted',
          '为 Cursor、VS Code、ZCode、Claude Code 等 16 款客户端分配独立数据目录，互不串号并支持一键桌面快启。',
        ),
        domBtn('ctrl-btn ctrl-accent', '新建第一个隔离实例', () => {
          openWizardForAdapter(adapters[0]?.adapter_id ?? 'vscode');
        }),
      );
      wrap.append(empty);
    } else {
      const list = domEl('div', 'mi-inst-list');
      for (const rec of instances) list.append(renderInstanceCard(rec));
      wrap.append(list);
    }

    if (adapters.length > 0) {
      wrap.append(renderCatalogSection());
    }

    host.append(wrap);
  };

  const refresh = async (silent = false): Promise<void> => {
    if (disposed) return;
    if (!isTauriRuntime()) {
      render();
      return;
    }
    if (!silent) {
      loading = true;
      errorState = null;
      render();
    }
    try {
      const [catRes, listRes] = await Promise.all([
        ipc.multiInstanceCatalog(),
        ipc.multiInstanceList(),
      ]);
      if (disposed) return;
      adapters = catRes;
      instances = listRes;
      errorState = null;
      syncStats();
    } catch (err) {
      if (disposed) return;
      if (isFeatureUnavailableError(err)) {
        errorState = { message: err.message, detail: null, liteBlocked: true };
      } else {
        const parts = extractErrorParts(err);
        errorState = { message: parts.message, detail: parts.detail };
      }
    } finally {
      loading = false;
      render();
      if (!silent) animateSection(host, false, 170);
    }
  };

  render();
  return {
    refresh,
    dispose: () => {
      disposed = true;
      launchFeedback.clear();
      host.replaceChildren();
    },
  };
}

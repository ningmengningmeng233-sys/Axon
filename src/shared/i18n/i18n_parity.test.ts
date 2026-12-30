import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import {
  applyDomLocale,
  ensureLocaleLoaded,
  getLocale,
  hydrateDom,
  LOCALE_ERROR_EVENT,
  LOCALE_STORAGE_KEY,
  onLocaleChange,
  setLocale,
  setLocaleLoaderForTest,
  syncConfigLocale,
  t,
  translateText,
} from './index.ts';
import { EN_DICT, EN_PATTERNS } from './en.ts';
import { renderSettingsSections, SETTINGS_GROUPS } from '../../panel/settings_schema.ts';
import { POSITIONING_TAGLINE } from '../../panel/onboarding.ts';
import { CH_META, PANEL_VIEW_LABELS, TOOL_LABELS } from '../../panel/ctx.ts';

const ROOT_URL = new URL('../../../', import.meta.url);
const CJK_RE = /[\u3400-\u9fff\uf900-\ufaff]/;
const HTML_FILES = [
  'index.html',
  'dashboard.html',
  'approve.html',
  'ball.html',
  'ball-menu.html',
  'edge-dock.html',
] as const;

function decodeHtmlEntities(raw: string): string {
  return raw
    .replace(/&amp;/g, '&')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&nbsp;/g, ' ')
    .replace(/&middot;/g, '·')
    .replace(/&rarr;/g, '→')
    .replace(/&larr;/g, '←')
    .replace(/&times;/g, '×');
}

function extractVisibleCjkFromHtml(html: string): string[] {
  const cleaned = html
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/<script[\s\S]*?<\/script>/gi, '')
    .replace(/<style[\s\S]*?<\/style>/gi, '')
    .replace(/<svg[\s\S]*?<\/svg>/gi, '');
  const out: string[] = [];
  for (const m of cleaned.matchAll(/\b(?:placeholder|title|aria-label|alt)\s*=\s*"([^"]+)"/gi)) {
    const s = decodeHtmlEntities(m[1]).replace(/\s+/g, ' ').trim();
    if (CJK_RE.test(s)) out.push(s);
  }
  for (const m of cleaned.matchAll(/>([^<]+)</g)) {
    const s = decodeHtmlEntities(m[1]).replace(/\s+/g, ' ').trim();
    if (CJK_RE.test(s)) out.push(s);
  }
  return out;
}

class FakeTextNode {
  readonly nodeType = 3;
  nodeValue: string;
  parentNode: FakeElement | null = null;
  constructor(text: string) {
    this.nodeValue = text;
  }
}

class FakeElement {
  readonly nodeType = 1;
  readonly tagName: string;
  readonly attrs = new Map<string, string>();
  readonly childNodes: Array<FakeElement | FakeTextNode> = [];
  parentNode: FakeElement | null = null;
  value = '';
  lang = 'zh-CN';

  constructor(tagName: string) {
    this.tagName = tagName.toUpperCase();
  }

  setAttribute(name: string, val: string): void {
    this.attrs.set(name, val);
  }

  getAttribute(name: string): string | null {
    return this.attrs.get(name) ?? null;
  }

  hasAttribute(name: string): boolean {
    return this.attrs.has(name);
  }

  append(...nodes: Array<FakeElement | FakeTextNode | string>): this {
    for (const n of nodes) {
      const child = typeof n === 'string' ? new FakeTextNode(n) : n;
      child.parentNode = this;
      this.childNodes.push(child);
    }
    return this;
  }

  get textContent(): string {
    return this.childNodes
      .map((c) => (c.nodeType === 3 ? c.nodeValue : c.textContent))
      .join('');
  }
}

test('Test 1: EN_DICT & EN_PATTERNS integrity, zero CJK values, zero single-char wildcard regexes & compact index.ts', () => {
  assert.equal(hydrateDom, applyDomLocale, 'hydrateDom must be exported as SPEC alias of applyDomLocale');

  const entries = Object.entries(EN_DICT);
  assert.ok(entries.length >= 1500, `expected comprehensive exact EN_DICT (>= 1500), got ${entries.length} entries`);
  for (const [key, val] of entries) {
    assert.ok(key.trim().length > 0, 'EN_DICT must not contain empty keys');
    assert.ok(val.trim().length > 0, `EN_DICT value for "${key}" must not be empty`);
    assert.doesNotMatch(val, CJK_RE, `EN_DICT value for "${key}" must have ZERO CJK chars: "${val}"`);
    const keyParams = [...key.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
    const valParams = [...val.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
    assert.deepEqual(
      valParams,
      keyParams,
      `placeholder mismatch for "${key}": expected {${keyParams.join(',')}}, got {${valParams.join(',')}}`,
    );
  }

  assert.equal(
    EN_DICT['中文用户的 AI 额度总管 + 本地安全连接器'],
    'AI Quota Hub & Local Security Bridge',
  );

  assert.ok(EN_PATTERNS.length >= 100, `expected >= 100 dynamic EN_PATTERNS, got ${EN_PATTERNS.length}`);
  const broadSingleCharWildcardRe = /^\^[\u4e00-\u9fff]\.\+/;
  const asciiSingleCharWildcardRe = /^\^[A-Za-z0-9$+<①②●「]\.\+/;
  for (const [re, rep] of EN_PATTERNS) {
    assert.ok(re instanceof RegExp, 'pattern key must be RegExp');
    assert.doesNotMatch(
      re.source,
      broadSingleCharWildcardRe,
      `EN_PATTERNS must have ZERO broad 1-char CJK wildcard regexes: /${re.source}/`,
    );
    assert.doesNotMatch(
      re.source,
      asciiSingleCharWildcardRe,
      `EN_PATTERNS must have ZERO 1-char ASCII/symbol wildcard regexes: /${re.source}/`,
    );
    assert.ok(
      !/[^\\]\.\+\?(?!\))/.test(re.source),
      `EN_PATTERNS must have ZERO uncaptured .+? prose abbreviations: /${re.source}/`,
    );
    if (typeof rep === 'string') {
      assert.ok(rep.length > 0, `pattern ${String(re)} replacer must be non-empty`);
      assert.match(rep, /\$\d/, `pattern ${String(re)} must be parameterized (static strings belong in EN_DICT)`);
      assert.doesNotMatch(rep, CJK_RE, `pattern ${String(re)} replacer must have ZERO CJK: "${rep}"`);
    } else {
      assert.equal(typeof rep, 'function');
    }
  }

  const indexSrc = readFileSync(new URL('./index.ts', import.meta.url), 'utf8');
  const lineCount = indexSrc.trimEnd().split(/\r?\n/).length;
  assert.ok(lineCount <= 180, `src/shared/i18n/index.ts must stay <= 180 lines (got ${lineCount})`);
  assert.doesNotMatch(indexSrc, /\bany\b|@ts-ignore/, 'index.ts must have 0 any and 0 @ts-ignore');
  assert.doesNotMatch(indexSrc, /void listenEvent</, 'index.ts must never use void listenEvent<');
});

test('Test 2: ALL 6 HTML windows translate every visible Chinese text, title & attribute with ZERO remaining CJK', async () => {
  await ensureLocaleLoaded('en');
  let totalChecked = 0;

  for (const rel of HTML_FILES) {
    const html = readFileSync(new URL(rel, ROOT_URL), 'utf8');
    const strings = extractVisibleCjkFromHtml(html);
    assert.ok(strings.length > 0, `${rel} should yield visible Chinese UI strings`);
    for (const src of strings) {
      const en = translateText(src, 'en');
      assert.ok(en.trim().length > 0, `${rel}: "${src}" translated to empty string`);
      assert.doesNotMatch(
        en,
        CJK_RE,
        `${rel}: untranslated CJK remained for "${src}" -> "${en}"`,
      );
      totalChecked += 1;
    }
  }
  assert.ok(totalChecked >= 340, `expected >= 340 HTML UI strings checked across 6 windows, got ${totalChecked}`);
});

test('Test 3: settings_schema, onboarding, updater_ctrl, ctx labels & dynamic runtime templates translate with ZERO CJK', async () => {
  await ensureLocaleLoaded('en');

  const generalGroup = SETTINGS_GROUPS.find((g) => g.id === 'general');
  assert.ok(generalGroup, 'general settings group must exist');
  const hostStub = { firstElementChild: null, innerHTML: '' };
  renderSettingsSections(hostStub as unknown as HTMLElement);
  assert.match(hostStub.innerHTML, /id="sel-ui-locale"/, 'general settings must render #sel-ui-locale');
  assert.match(hostStub.innerHTML, /简体中文（默认）/);
  assert.match(hostStub.innerHTML, /English/);

  const settingsStrings = extractVisibleCjkFromHtml(hostStub.innerHTML);
  assert.ok(settingsStrings.length >= 80, `expected >= 80 settings UI strings, got ${settingsStrings.length}`);
  for (const s of settingsStrings) {
    const en = translateText(s, 'en');
    assert.doesNotMatch(en, CJK_RE, `settings_schema string left CJK: "${s}" -> "${en}"`);
  }

  assert.equal(
    translateText(POSITIONING_TAGLINE, 'en'),
    'AI Quota Hub & Local Security Bridge',
  );
  for (const obStr of [
    '看额度和花费',
    '让 AI 安全操作文件夹',
    '两个都要',
    '收起更多功能',
    '展开更多功能（已收纳 3 项）',
    '已切换为「看额度和花费」模式，随时可在设置中调整',
  ]) {
    const en = translateText(obStr, 'en');
    assert.doesNotMatch(en, CJK_RE, `onboarding string left CJK: "${obStr}" -> "${en}"`);
  }

  for (const upStr of [
    '发现新版本 v2.4.0',
    '一键升级',
    '正在升级…',
    '稍后',
    '正在下载新版本 v2.4.0（65%）',
    '正在校验签名与安装包完整性…',
    '新版本 v2.4.0 已就绪，正在重启应用…',
    '已自动回滚',
    '新版本启动未通过自检，已恢复到可用版本，原有数据未受影响',
    '升级失败',
    '检查更新失败',
    '当前已是最新版 v2.4.0',
  ]) {
    const en = translateText(upStr, 'en');
    assert.doesNotMatch(en, CJK_RE, `updater_ctrl string left CJK: "${upStr}" -> "${en}"`);
  }

  for (const v of Object.values(TOOL_LABELS)) {
    const en = translateText(v, 'en');
    assert.doesNotMatch(en, CJK_RE, `TOOL_LABELS "${v}" -> "${en}"`);
  }
  for (const v of Object.values(PANEL_VIEW_LABELS)) {
    const en = translateText(v, 'en');
    assert.doesNotMatch(en, CJK_RE, `PANEL_VIEW_LABELS "${v}" -> "${en}"`);
  }
  for (const [, name, desc] of CH_META) {
    assert.doesNotMatch(translateText(name, 'en'), CJK_RE, `CH_META name "${name}"`);
    assert.doesNotMatch(translateText(desc, 'en'), CJK_RE, `CH_META desc "${desc}"`);
  }

  const dynamicSamples = [
    '已选 4 项',
    '5/5 显示',
    '共 18 条',
    '发现新版本 v2.4.0',
    '近 7 天',
    '近 30 天',
    '已用 82%',
    '剩余 18%',
    '约 15 分钟',
    '已运行 3h 20m',
    '允许同类命令（git status）',
    '等 3 个（共 8 个）',
    '今日 · 日预算 64%',
    '耗时 12秒 · 点击查看',
    '云电脑已连接 · 38ms',
    '2h 10m 后重置',
    '智枢 v2.4.0（绿色便携）',
  ];
  for (const sample of dynamicSamples) {
    const en = translateText(sample, 'en');
    assert.notEqual(en, sample);
    assert.doesNotMatch(en, CJK_RE, `dynamic template "${sample}" left CJK -> "${en}"`);
  }

  const prev = getLocale();
  try {
    await setLocale('en');
    const parameterized = t('已导出 {fmt} 账单至 {file}', { fmt: 'CSV', file: 'axon-usage.csv' });
    assert.doesNotMatch(parameterized, CJK_RE);
    assert.ok(parameterized.includes('CSV') && parameterized.includes('axon-usage.csv'));
  } finally {
    await setLocale(prev);
  }
});

test('Test 4: Lossless zh-CN -> en -> zh-CN DOM round-trip, user-data class protection, detached null root & import error fallback', async () => {
  const globals = globalThis as Record<string, unknown>;
  const prevDoc = globals.document;
  const prevStorage = globals.localStorage;
  const prevWin = globals.window;
  const prevCustomEv = globals.CustomEvent;
  const store = new Map<string, string>();

  const docEl = new FakeElement('HTML');
  const body = new FakeElement('BODY');
  const header = new FakeElement('HEADER');
  header.setAttribute('aria-label', '云电脑连接控制条');
  const titleSpan = new FakeElement('SPAN').append('套餐额度与余量');
  const tagline = new FakeElement('DIV').append('中文用户的 AI 额度总管 + 本地安全连接器');
  const connectBtn = new FakeElement('BUTTON').append('开始连接');
  connectBtn.setAttribute('title', '一键复制连接地址');

  const searchInput = new FakeElement('INPUT');
  searchInput.setAttribute('placeholder', '搜索设置项…');
  searchInput.value = '用户自己输入的中文内容不可被篡改';

  const ruleTextarea = new FakeElement('TEXTAREA').append('文本框内的用户中文规则原样保留');
  ruleTextarea.setAttribute('placeholder', '项目红线规矩…');
  ruleTextarea.value = '禁止删除生产数据';

  const codeEl = new FakeElement('CODE').append('const msg = "代码内中文不翻译";');
  const preEl = new FakeElement('PRE').append('日志原文保持不变');
  const svgEl = new FakeElement('SVG').append(new FakeElement('TEXT').append('SVG内文字跳过'));
  const skippedDiv = new FakeElement('DIV').append('显式跳过翻译节点');
  skippedDiv.setAttribute('data-i18n-skip', '1');

  const wsNameSpan = new FakeElement('SPAN').append('开始连接');
  wsNameSpan.setAttribute('class', 'ws-name');
  const codeBoxDiv = new FakeElement('DIV').append('套餐额度与余量');
  codeBoxDiv.setAttribute('class', 'code-box');
  const logBoxDiv = new FakeElement('DIV').append(new FakeElement('SPAN').append('一键升级'));
  logBoxDiv.setAttribute('class', 'log-box');

  header.append(titleSpan, tagline, connectBtn);
  body.append(header, searchInput, ruleTextarea, codeEl, preEl, svgEl, skippedDiv, wsNameSpan, codeBoxDiv, logBoxDiv);
  docEl.append(body);

  const fakeDoc = {
    nodeType: 9,
    title: '智枢 · 使用仪表板',
    documentElement: docEl,
    body,
  };

  const notified: string[] = [];
  const unsub = onLocaleChange((loc) => notified.push(loc));

  try {
    globals.localStorage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => { store.set(k, v); },
      removeItem: (k: string) => { store.delete(k); },
    };
    globals.document = fakeDoc;

    await setLocale('en');
    assert.equal(getLocale(), 'en');
    assert.equal(store.get(LOCALE_STORAGE_KEY), 'en');
    assert.equal(docEl.lang, 'en');
    assert.equal(fakeDoc.title, 'Axon · Usage Dashboard');
    assert.equal(tagline.textContent, 'AI Quota Hub & Local Security Bridge');
    assert.doesNotMatch(titleSpan.textContent, CJK_RE);
    assert.doesNotMatch(connectBtn.textContent, CJK_RE);
    assert.doesNotMatch(header.getAttribute('aria-label') ?? '', CJK_RE);
    assert.doesNotMatch(connectBtn.getAttribute('title') ?? '', CJK_RE);
    assert.doesNotMatch(searchInput.getAttribute('placeholder') ?? '', CJK_RE);
    assert.doesNotMatch(ruleTextarea.getAttribute('placeholder') ?? '', CJK_RE);

    // Input values, skipped tags, and user-data classes (.ws-name, .code-box, .log-box) MUST never be mutated
    assert.equal(searchInput.value, '用户自己输入的中文内容不可被篡改');
    assert.equal(ruleTextarea.value, '禁止删除生产数据');
    assert.equal(ruleTextarea.textContent, '文本框内的用户中文规则原样保留');
    assert.equal(codeEl.textContent, 'const msg = "代码内中文不翻译";');
    assert.equal(preEl.textContent, '日志原文保持不变');
    assert.equal(svgEl.textContent, 'SVG内文字跳过');
    assert.equal(skippedDiv.textContent, '显式跳过翻译节点');
    assert.equal(wsNameSpan.textContent, '开始连接', '.ws-name user workspace name must not be translated');
    assert.equal(codeBoxDiv.textContent, '套餐额度与余量', '.code-box content must not be translated');
    assert.equal(logBoxDiv.textContent, '一键升级', '.log-box nested content must not be translated');
    hydrateDom(logBoxDiv.childNodes[0] as unknown as ParentNode);
    assert.equal(logBoxDiv.textContent, '一键升级', 'subtree hydration inside .log-box must still be skipped');

    // Detached node (parentNode === null) passed to applyDomLocale(null) MUST NOT rescan full document
    const unhydratedBadge = new FakeElement('SPAN').append('已选 9 项');
    header.append(unhydratedBadge);
    applyDomLocale(null);
    assert.equal(unhydratedBadge.textContent, '已选 9 项', 'applyDomLocale(null) must return immediately without full-document rescan');

    // Hydrating the attached badge directly translates and tracks original Chinese
    hydrateDom(unhydratedBadge as unknown as ParentNode);
    assert.equal(unhydratedBadge.textContent, '9 selected');

    // Switch back to zh-CN without restart -> 100% lossless restoration
    await setLocale('zh-CN');
    assert.equal(getLocale(), 'zh-CN');
    assert.equal(store.get(LOCALE_STORAGE_KEY), 'zh-CN');
    assert.equal(docEl.lang, 'zh-CN');
    assert.equal(fakeDoc.title, '智枢 · 使用仪表板');
    assert.equal(titleSpan.textContent, '套餐额度与余量');
    assert.equal(tagline.textContent, '中文用户的 AI 额度总管 + 本地安全连接器');
    assert.equal(connectBtn.textContent, '开始连接');
    assert.equal(header.getAttribute('aria-label'), '云电脑连接控制条');
    assert.equal(connectBtn.getAttribute('title'), '一键复制连接地址');
    assert.equal(searchInput.getAttribute('placeholder'), '搜索设置项…');
    assert.equal(ruleTextarea.getAttribute('placeholder'), '项目红线规矩…');
    assert.equal(unhydratedBadge.textContent, '已选 9 项');
    assert.equal(searchInput.value, '用户自己输入的中文内容不可被篡改');
    assert.deepEqual(notified, ['en', 'zh-CN']);
    assert.equal(translateText('套餐额度与余量', 'zh-CN'), '套餐额度与余量');

    // Simulate lazy import('./en.ts') failure: must revert to zh-CN and emit axon:locale-error event
    const dispatched: Array<{ type: string; detail: unknown }> = [];
    class FakeCustomEvent {
      readonly type: string;
      readonly detail: unknown;
      constructor(type: string, init?: { detail?: unknown }) {
        this.type = type;
        this.detail = init?.detail;
      }
    }
    globals.CustomEvent = FakeCustomEvent;
    globals.window = {
      dispatchEvent: (ev: { type: string; detail: unknown }) => {
        dispatched.push({ type: ev.type, detail: ev.detail });
        return true;
      },
    };
    setLocaleLoaderForTest(() => Promise.reject(new Error('chunk_network_fail')));
    syncConfigLocale('en');
    await new Promise((r) => setTimeout(r, 15));
    assert.equal(getLocale(), 'zh-CN', 'failed locale load must safely revert runtime locale to zh-CN');
    assert.equal(store.get(LOCALE_STORAGE_KEY), 'zh-CN', 'failed locale load must revert stored locale to zh-CN');
    assert.equal(docEl.lang, 'zh-CN');
    assert.equal(dispatched.length, 1, 'failed locale load must emit axon:locale-error CustomEvent');
    assert.equal(dispatched[0].type, LOCALE_ERROR_EVENT);
    assert.match(JSON.stringify(dispatched[0].detail), /chunk_network_fail/);
  } finally {
    setLocaleLoaderForTest(null);
    unsub();
    if (prevDoc === undefined) delete globals.document;
    else globals.document = prevDoc;
    if (prevStorage === undefined) delete globals.localStorage;
    else globals.localStorage = prevStorage;
    if (prevWin === undefined) delete globals.window;
    else globals.window = prevWin;
    if (prevCustomEv === undefined) delete globals.CustomEvent;
    else globals.CustomEvent = prevCustomEv;
    await ensureLocaleLoaded('en');
    await setLocale('zh-CN');
  }
});

test('Test 5: vite.config.ts isolates lazy i18n-en chunk, all 6 windows mount initWindowLocale cleanly, and bundle gate enforces budgets', () => {
  const viteSrc = readFileSync(new URL('vite.config.ts', ROOT_URL), 'utf8');
  const i18nChunkIdx = viteSrc.indexOf("return 'i18n-en'");
  const coreChunkIdx = viteSrc.indexOf("return 's-core'");
  assert.ok(i18nChunkIdx > 0, "vite.config.ts must isolate 'i18n-en' chunk");
  assert.ok(i18nChunkIdx < coreChunkIdx, "'i18n-en' rule must precede generic '/src/shared/' -> 's-core' rule");

  const gateSrc = readFileSync(new URL('scripts/check_release_bundle.mjs', ROOT_URL), 'utf8');
  assert.match(gateSrc, /1228800/);
  assert.match(gateSrc, /184320/);
  assert.match(gateSrc, /i18n-en\.js/);
  assert.match(gateSrc, /staticI18nEnImportRe/);

  for (const entryRel of [
    'src/panel/main.ts',
    'src/dashboard/main.ts',
    'src/approve/main.ts',
    'src/ball/main.ts',
    'src/ball-menu/main.ts',
    'src/edge-dock/main.ts',
  ]) {
    const src = readFileSync(new URL(entryRel, ROOT_URL), 'utf8');
    assert.match(src, /initWindowLocale\(/, `${entryRel} must mount initWindowLocale`);
    assert.doesNotMatch(src, /void listenEvent</, `${entryRel} must not contain void listenEvent<`);
  }

  const distEnUrl = new URL('dist/a/i18n-en.js', ROOT_URL);
  if (existsSync(distEnUrl)) {
    const enBytes = new TextEncoder().encode(readFileSync(distEnUrl, 'utf8')).byteLength;
    assert.ok(enBytes <= 184_320, `dist/a/i18n-en.js must be <= 180 KiB (got ${enBytes} B)`);
    const staticRe = /\bimport\s+(?:[^'"]*?\s+from\s+)?["']\.\/i18n-en\.js["']/;
    for (const coreJs of ['dist/a/main.js', 'dist/a/s-core.js', 'dist/a/dashboard.js']) {
      const u = new URL(coreJs, ROOT_URL);
      if (existsSync(u)) {
        assert.doesNotMatch(readFileSync(u, 'utf8'), staticRe, `${coreJs} must not statically import i18n-en.js`);
      }
    }
  }
});

test('Test 6: Anti-Wildcard Hijack Protection & Semantic zh -> en Accuracy on 20+ Core UI Strings', async () => {
  await ensureLocaleLoaded('en');

  // (a) Synthetic unmapped Chinese sentences & user workspace strings MUST NOT be hijacked into unrelated English prose
  const unmappedSyntheticSentences = [
    '你好世界这是一句完全不存在的测试文案。',
    '由用户自定义的奇怪项目名。',
    '先随便写一条不存在的错误提示。',
    '不可预期的陌生错误：测试',
    '工作区 /Users/测试项目 · 个人备注',
    '复制一段用户自己记录的中文备忘。',
    '不存在的未知报错：失败',
    '自定义个人文件夹 · 无',
    '第一行用户自己写的随笔。',
  ];
  for (const s of unmappedSyntheticSentences) {
    assert.equal(
      translateText(s, 'en'),
      s,
      `unmapped synthetic Chinese string "${s}" was hijacked into "${translateText(s, 'en')}"`,
    );
  }

  // Known exact label prefix with user path translates ONLY the exact label without mutating user path
  assert.equal(
    translateText('当前文件夹：/Users/测试项目', 'en'),
    'Current Folder: /Users/测试项目',
  );

  // (b) Explicit semantic zh -> en accuracy assertions on 20+ core UI strings & former wildcard collision pairs
  const semanticPairs: ReadonlyArray<readonly [string, string]> = [
    // Positioning B
    ['中文用户的 AI 额度总管 + 本地安全连接器', 'AI Quota Hub & Local Security Bridge'],
    // Onboarding 3 choices
    ['看额度和花费', 'Quota & Spend'],
    ['让 AI 安全操作文件夹', 'Safe AI Folder Access'],
    ['两个都要', 'Both (Full Suite)'],
    // Update banner & actions
    ['发现新版本 v2.4.0', 'New version v2.4.0 available'],
    ['正在下载新版本 v2.4.0（65%）', 'Downloading update v2.4.0 (65%)'],
    ['一键升级', 'Upgrade Now'],
    ['正在升级…', 'Upgrading...'],
    ['已自动回滚', 'Auto-Rolled Back'],
    ['检查更新失败', 'Update Check Failed'],
    // Settings labels
    ['界面语言', 'Interface Language'],
    ['简体中文（默认）', 'Chinese (Simplified)'],
    ['实验室 / 高级', 'Labs / Advanced'],
    ['软件更新策略', 'Update Policy'],
    ['发现新版本提醒（默认）', 'Notify on New Version (Default)'],
    // Approve window risk & decision controls
    ['高危红线', 'Critical Redline'],
    ['需要确认', 'Confirm Required'],
    ['仅本次允许', 'Allow Once'],
    ['拒绝此项', 'Deny Request'],
    // Dashboard headers & tabs
    ['智枢 · 使用仪表板', 'Axon · Usage Dashboard'],
    ['用量总览', 'Usage Overview'],
    ['模型验真', 'Model Verify'],
    ['流式测速', 'Speed Test'],
    // Status badges, tray & disambiguated former collisions
    ['开始连接', 'Connect'],
    ['停止连接', 'Disconnect'],
    ['已连接', 'Connected'],
    ['未连接', 'Disconnected'],
    ['已命中', 'Hit'],
    ['接入教程', 'Setup Guide'],
  ];

  assert.ok(semanticPairs.length >= 20);
  for (const [zh, expectedEn] of semanticPairs) {
    assert.equal(
      translateText(zh, 'en'),
      expectedEn,
      `semantic mismatch for "${zh}": expected "${expectedEn}", got "${translateText(zh, 'en')}"`,
    );
    // Repeated call exercises trCache memoization and returns identical output
    assert.equal(translateText(zh, 'en'), expectedEn);
  }
});

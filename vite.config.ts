import { defineConfig } from 'vite';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const pkg = JSON.parse(readFileSync(resolve(__dirname, 'package.json'), 'utf8')) as { version: string };
const appVersion = String(pkg.version || '').trim();
const gitSha = (() => {
  try {
    return execFileSync('git', ['rev-parse', '--short', 'HEAD'], { cwd: __dirname }).toString('utf8').trim() || 'unknown';
  } catch {
    return 'unknown';
  }
})();

const fusionTier = (process.env.VITE_FUSION_TIER || 'L3').trim();
const enableB04Raw = process.env.VITE_ENABLE_B04 ?? (fusionTier === 'L2' || fusionTier === 'L3' ? '1' : '0');
const enableP1Raw = process.env.VITE_ENABLE_P1 ?? (fusionTier === 'L3' ? '1' : '0');
const enableB04 = enableB04Raw === '1' || enableB04Raw === 'true';
const enableP1 = enableP1Raw === '1' || enableP1Raw === 'true';
const publicDist = process.env.VITE_PUBLIC_DIST === '1' || process.env.VITE_PUBLIC_DIST === 'true';
const buildChannel = publicDist ? 'public' : 'private';
const featRulesRaw = process.env.VITE_FEAT_RULES ?? '1';
const featMultiRaw = process.env.VITE_FEAT_MULTI_INSTANCE ?? '1';
const featAgentRules = featRulesRaw === '1' || featRulesRaw === 'true';
const featMultiInstance = featMultiRaw === '1' || featMultiRaw === 'true';
const buildEditionRaw = (process.env.VITE_AXON_EDITION || '').trim().toLowerCase();
const buildEdition: 'lite' | 'full' =
  buildEditionRaw === 'lite' || buildEditionRaw === 'full'
    ? buildEditionRaw
    : featAgentRules && featMultiInstance
      ? 'full'
      : 'lite';

export default defineConfig({
  clearScreen: false,
  define: {
    __APP_VERSION__: JSON.stringify(appVersion),
    __FUSION_ENABLE_B04__: JSON.stringify(enableB04),
    __FUSION_ENABLE_P1__: JSON.stringify(enableP1),
    __AXON_PUBLIC_DIST__: JSON.stringify(publicDist),
    __AXON_FEAT_RULES__: JSON.stringify(featAgentRules),
    __AXON_FEAT_MULTI_INSTANCE__: JSON.stringify(featMultiInstance),
    __AXON_EDITION__: JSON.stringify(buildEdition),
    'import.meta.env.VITE_FUSION_TIER': JSON.stringify(fusionTier),
    'import.meta.env.VITE_ENABLE_B04': JSON.stringify(enableB04),
    'import.meta.env.VITE_ENABLE_P1': JSON.stringify(enableP1),
    'import.meta.env.VITE_PUBLIC_DIST': JSON.stringify(publicDist),
    'import.meta.env.VITE_FEAT_RULES': JSON.stringify(featAgentRules),
    'import.meta.env.VITE_FEAT_MULTI_INSTANCE': JSON.stringify(featMultiInstance),
    'import.meta.env.VITE_AXON_EDITION': JSON.stringify(buildEdition),
  },
  esbuild: { legalComments: 'none', drop: ['console', 'debugger'] },
  plugins: [
    {
      name: 'prune-disabled-features',
      enforce: 'pre',
      resolveId(source) {
        if (!featAgentRules && (source.endsWith('/agent_rules_view.ts') || source === './agent_rules_view.ts' || source.endsWith('/safe_text.ts'))) {
          return '\0axon-disabled-rules';
        }
        if (!featMultiInstance && (source.endsWith('/multi_instance_view.ts') || source === './multi_instance_view.ts')) {
          return '\0axon-disabled-multi';
        }
        return null;
      },
      load(id) {
        if (id === '\0axon-disabled-rules') return 'export function createAgentRulesController(){return null;}';
        if (id === '\0axon-disabled-multi') return 'export function createMultiInstanceView(){return null;}';
        return null;
      },
      transform(code, id) {
        const nid = id.replace(/\\/g, '/');
        if (!featAgentRules && nid.endsWith('/src/dashboard/dashboard.css')) {
          const cut = code.indexOf('/* v2.6.0 宽窗规则与提示词中心');
          if (cut >= 0) {
            return { code: code.slice(0, cut) + '.ar-lite-card{margin:auto;padding:18px}\n', map: null };
          }
        }
        if (!featMultiInstance && nid.endsWith('/src/panel/panel.css')) {
          const cut = code.indexOf('/* v2.6.0 客户端多开管理器');
          if (cut >= 0) {
            return { code: code.slice(0, cut) + '.mi-lite-guide{display:flex;flex-direction:column;gap:8px;padding:12px}.mi-lite-title{font-size:13px;font-weight:700;color:var(--z)}.mi-lite-desc{margin:0;font-size:12px;color:var(--j);line-height:1.5}.mi-lite-actions{display:flex;gap:8px}\n', map: null };
          }
        }
        if ((!featAgentRules || !featMultiInstance) && nid.endsWith('/src/shared/i18n/en.ts')) {
          let out = code;
          if (!featAgentRules) {
            const mStart = out.indexOf('// ── v2.6.0 规则与提示词中心 (@feature:agent-rules) ──');
            const mEnd = out.indexOf('// ── v2.6.0 客户端多开管理器 (@feature:multi-instance) ──');
            if (mStart >= 0 && mEnd > mStart) {
              const keepLines = out
                .slice(mStart, mEnd)
                .split('\n')
                .slice(0, 11)
                .join('\n');
              out = out.slice(0, mStart) + keepLines + '\n  ' + out.slice(mEnd);
            }
          }
          if (!featMultiInstance) {
            const mStart = out.indexOf('// ── v2.6.0 客户端多开管理器 (@feature:multi-instance) ──');
            const endMatch = /\}\);\r?\nexport const EN_DICT/.exec(out);
            const mEnd = endMatch ? endMatch.index : -1;
            if (mStart >= 0 && mEnd > mStart) {
              const keepLines = out
                .slice(mStart, mEnd)
                .split(/\r?\n/)
                .slice(0, 9)
                .join('\n');
              out = out.slice(0, mStart) + keepLines + '\n' + out.slice(mEnd);
            }
          }
          return { code: out, map: null };
        }
        return null;
      },
    },
    {
      name: 'trim-html',
      transformIndexHtml: (html) =>
        html
          .replace(/<!--[\s\S]*?-->/g, '')
          .replace(/>\s+</g, '><')
          .replace(/\s{2,}/g, ' ')
          .replace(/ \/>/g, '/>')
          .replace(/ xmlns="http:\/\/www\.w3\.org\/2000\/svg"/g, '')
          .replace(/ (?:crossorigin|type="button"|title="")/g, '')
          .trim(),
      generateBundle(_, bundle) {
        for (const item of Object.values(bundle)) {
          if (item.type === 'asset' && item.fileName.endsWith('.css') && typeof item.source === 'string') {
            item.source = item.source
              .replace(/-webkit-(?:backdrop-filter|user-select):[^;}]+;?/g, '')
              .replace(/([: ,])0px\b/g, '$10')
              .replace(/([: ,(])0(\.\d+)/g, '$1$2')
              .replace(/;}/g, '}');
          }
        }
        this.emitFile({
          type: 'asset',
          fileName: 'channel.json',
          source: JSON.stringify({
            channel: buildChannel,
            edition: buildEdition,
            featAgentRules,
            featMultiInstance,
            version: appVersion,
            gitSha,
            builtAt: new Date().toISOString(),
          }),
        });
      },
    },
  ],
  server: {
    port: 1420,
    strictPort: true,
  },
  build: {
    outDir: publicDist ? 'dist-public' : 'dist',
    emptyOutDir: true,
    sourcemap: false,
    target: 'es2022',
    cssTarget: 'chrome115',
    minify: 'esbuild',
    modulePreload: false,
    rollupOptions: {
      input: {
        main: resolve(__dirname, 'index.html'),
        ball: resolve(__dirname, 'ball.html'),
        approve: resolve(__dirname, 'approve.html'),
        dashboard: resolve(__dirname, 'dashboard.html'),
        edgeDock: resolve(__dirname, 'edge-dock.html'),
        ballMenu: resolve(__dirname, 'ball-menu.html'),
      },
      output: {
        entryFileNames: 'a/[name].js',
        chunkFileNames: 'a/[name].js',
        assetFileNames: 'a/[name][extname]',
        manualChunks(id) {
          const nid = id.replace(/\\/g, '/');
          if (nid.includes('/src/shared/i18n/en.')) {
            return 'i18n-en';
          }
          if (
            nid.includes('/src/shared/analytics.') ||
            nid.includes('/src/shared/brand_icons.') ||
            nid.includes('/src/shared/prism_fx.')
          ) {
            return 's-charts';
          }
          if (nid.includes('@tauri-apps') || nid.includes('/src/shared/')) {
            return 's-core';
          }
          return undefined;
        },
      },
    },
  },
});
